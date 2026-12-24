//! Self-contained C11 runtime header (`kraken_rt.h`) embedded into generated C files.
//! Zero external dependencies beyond standard C11 libc + `<math.h>`.

pub const KRAKEN_RUNTIME_H: &str = r#"#define _POSIX_C_SOURCE 200809L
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
#if defined(__linux__)
#include <errno.h>
#include <sys/random.h>
#endif

/* ============================================================================
 * Kraken C11 Runtime (v0.1)
 * ============================================================================ */

typedef __int128 kr_i128;
typedef unsigned __int128 kr_u128;

#if defined(__GNUC__) || defined(__clang__)
#define KR_UNUSED __attribute__((unused))
#define KR_NOINLINE __attribute__((noinline))
#else
#define KR_UNUSED
#define KR_NOINLINE
#endif

#if defined(__SANITIZE_ADDRESS__)
#define KR_SANITIZER_ACTIVE 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define KR_SANITIZER_ACTIVE 1
#endif
#endif

#define KR_I128_MIN ((kr_i128)((kr_u128)1 << 127))
#define KR_I128_MAX ((kr_i128)(((kr_u128)1 << 127) - 1))
#define KR_U128_MAX (~(kr_u128)0)

KR_UNUSED static _Noreturn void kr_panic(const char* msg) {
    fflush(stdout);
    fprintf(stderr, "kraken panic: %s\n", msg);
    abort();
}

KR_UNUSED static _Noreturn void kr_panic_oob(size_t idx, size_t len) {
    fflush(stdout);
    fprintf(stderr, "kraken panic: list index out of bounds: index %zu, len %zu\n", idx, len);
    abort();
}

KR_UNUSED static _Noreturn void kr_panic_array_oob(size_t idx, size_t len) {
    fflush(stdout);
    fprintf(stderr, "kraken panic: array index out of bounds: index %zu, len %zu\n", idx, len);
    abort();
}

/* ============================================================================
 * Sized-Free Runtime Allocator
 *
 * Three compile-time modes:
 *   1. `-DKR_CHECK_ALLOC_SIZE`: stores a 16-byte header recording exact size +
 *      magic and aborts if `kr_free` / `kr_xrealloc` passes a mismatched size
 *      or frees twice.
 *   2. `-DKR_PLAIN_MALLOC` (or under AddressSanitizer / custom `malloc` macro):
 *      delegates directly to system `malloc`/`calloc`/`realloc`/`free`.
 *   3. Default: fast headerless per-thread size-class free lists (16..512 B in
 *      16-byte steps, 16-byte aligned, 256 KiB bump slabs). Memory freed from
 *      small classes returns to the thread's free lists rather than the OS.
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
    if (size > SIZE_MAX - 16u) kr_panic("out of memory");
    uint8_t* raw = (uint8_t*)malloc(size + 16u);
    if (!raw) kr_panic("out of memory");
    KrAllocHdr hdr = { KR_ALLOC_LIVE_MAGIC, size };
    memcpy(raw, &hdr, sizeof(hdr));
    return raw + 16u;
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_panic("out of memory");
    size_t total = count * size;
    if (total > SIZE_MAX - 16u) kr_panic("out of memory");
    uint8_t* raw = (uint8_t*)calloc(1u, total + 16u);
    if (!raw) kr_panic("out of memory");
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
        kr_panic("double free or corrupted allocation");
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
            kr_panic("allocator size mismatch: realloc NULL with non-zero old size");
        }
        return kr_xmalloc(new_size);
    }
    uint8_t* raw = (uint8_t*)ptr - 16u;
    KrAllocHdr hdr;
    memcpy(&hdr, raw, sizeof(hdr));
    if (hdr.magic != KR_ALLOC_LIVE_MAGIC) {
        kr_panic("realloc on freed or corrupted allocation");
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
    if (new_size > SIZE_MAX - 16u) kr_panic("out of memory");
    uint8_t* nraw = (uint8_t*)realloc(raw, new_size + 16u);
    if (!nraw) kr_panic("out of memory");
    hdr.size = new_size;
    memcpy(nraw, &hdr, sizeof(hdr));
    return nraw + 16u;
}

#elif defined(KR_PLAIN_MALLOC) || defined(KR_SANITIZER_ACTIVE) || defined(malloc)

KR_UNUSED static inline void* kr_xmalloc(size_t size) {
    if (size == 0) return NULL;
    void* p = malloc(size);
    if (!p) kr_panic("out of memory");
    return p;
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_panic("out of memory");
    void* p = calloc(count, size);
    if (!p) kr_panic("out of memory");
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
    if (!p) kr_panic("out of memory");
    return p;
}

#else

#define KR_SMALL_MAX ((size_t)512)
#define KR_SLAB_MIN ((size_t)(256 * 1024))
#define KR_SLAB_MAX ((size_t)(4 * 1024 * 1024))

typedef struct KrAllocState {
    void* fl[33];
    uint8_t* slab_cur;
    size_t slab_rem;
    size_t slab_next;
} KrAllocState;

static _Thread_local KrAllocState kr_tls;

KR_UNUSED KR_NOINLINE static void* kr_alloc_refill(KrAllocState* st, size_t b) {
    if (st->slab_rem >= 16u) {
        size_t rem_c = st->slab_rem >> 4;
        if (rem_c >= 1u && rem_c <= 32u) {
            void* head = st->fl[rem_c];
            memcpy(st->slab_cur, &head, sizeof(void*));
            st->fl[rem_c] = st->slab_cur;
        }
    }
    size_t slab_sz = st->slab_next ? st->slab_next : KR_SLAB_MIN;
    uint8_t* chunk = (uint8_t*)malloc(slab_sz);
    if (!chunk) kr_panic("out of memory");
    st->slab_next = slab_sz < KR_SLAB_MAX ? slab_sz * 2u : KR_SLAB_MAX;
    st->slab_cur = chunk + b;
    st->slab_rem = slab_sz - b;
    return chunk;
}

KR_UNUSED static inline void* kr_xmalloc(size_t size) {
    if (size == 0) return NULL;
    if (size > KR_SMALL_MAX) {
        void* p = malloc(size);
        if (!p) kr_panic("out of memory");
        return p;
    }
    KrAllocState* st = &kr_tls;
    size_t c = (size + 15u) >> 4;
    void* f = st->fl[c];
    if (f != NULL) {
        void* next;
        memcpy(&next, f, sizeof(void*));
        st->fl[c] = next;
        return f;
    }
    size_t b = c << 4;
    if (st->slab_rem >= b) {
        void* p = st->slab_cur;
        st->slab_cur += b;
        st->slab_rem -= b;
        return p;
    }
    return kr_alloc_refill(st, b);
}

KR_UNUSED static inline void kr_free(void* ptr, size_t size) {
    if (ptr == NULL || size == 0) return;
    if (size > KR_SMALL_MAX) {
        free(ptr);
        return;
    }
    KrAllocState* st = &kr_tls;
    size_t c = (size + 15u) >> 4;
    void* head = st->fl[c];
    memcpy(ptr, &head, sizeof(void*));
    st->fl[c] = ptr;
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_panic("out of memory");
    size_t total = count * size;
    if (total > KR_SMALL_MAX) {
        void* p = calloc(count, size);
        if (!p) kr_panic("out of memory");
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
    if (old_size > KR_SMALL_MAX && new_size > KR_SMALL_MAX) {
        void* p = realloc(ptr, new_size);
        if (!p) kr_panic("out of memory");
        return p;
    }
    if (old_size <= KR_SMALL_MAX && new_size <= KR_SMALL_MAX) {
        size_t oc = (old_size + 15u) >> 4;
        size_t nc = (new_size + 15u) >> 4;
        if (oc == nc) return ptr;
    }
    void* q = kr_xmalloc(new_size);
    size_t copy_n = old_size < new_size ? old_size : new_size;
    if (copy_n > 0) memcpy(q, ptr, copy_n);
    kr_free(ptr, old_size);
    return q;
}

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

typedef struct KrOpt_strview {
    bool is_some;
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

KR_UNUSED static inline void kr_str_drop(KrStr* s) {
    if (s->ptr != NULL) {
        kr_free(s->ptr, s->cap);
    }
    s->ptr = NULL;
    s->len = 0;
    s->cap = 0;
}

KR_UNUSED static inline bool kr_strview_eq(KrStrView a, KrStrView b) {
    if (a.len != b.len) return false;
    if (a.len == 0) return true;
    return memcmp(a.ptr, b.ptr, a.len) == 0;
}

KR_UNUSED static inline int kr_strview_cmp(KrStrView a, KrStrView b) {
    size_t m = a.len < b.len ? a.len : b.len;
    int r = (m > 0) ? memcmp(a.ptr, b.ptr, m) : 0;
    if (r != 0) return r;
    if (a.len < b.len) return -1;
    if (a.len > b.len) return 1;
    return 0;
}

KR_UNUSED static inline bool kr_str_eq(KrStr a, KrStr b) {
    return kr_strview_eq(kr_str_as_view(&a), kr_str_as_view(&b));
}

KR_UNUSED static inline int kr_str_cmp(KrStr a, KrStr b) {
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
        out.is_some = false;
        out.val.ptr = NULL;
        out.val.len = 0;
        return out;
    }
    out.is_some = true;
    out.val.ptr = s.ptr + start;
    out.val.len = end - start;
    return out;
}

KR_UNUSED static inline KrStrView kr_strview_slice_checked(KrStrView s, size_t start, size_t end) {
    KrOpt_strview o = kr_strview_slice_opt(s, start, end);
    if (!o.is_some) {
        kr_panic("string slice out of bounds or not on UTF-8 character boundary");
    }
    return o.val;
}

KR_UNUSED static inline bool kr_is_ascii_space(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\n' || b == '\r' || b == '\v' || b == '\f';
}

KR_UNUSED static inline KrStrView kr_strview_trim(KrStrView s) {
    size_t start = 0;
    size_t end = s.len;
    while (start < end && kr_is_ascii_space(s.ptr[start])) start++;
    while (end > start && kr_is_ascii_space(s.ptr[end - 1])) end--;
    KrStrView out;
    out.ptr = s.ptr + start;
    out.len = end - start;
    return out;
}

KR_UNUSED static KrRes_str_strview kr_read_file(KrStrView path) {
    KrRes_str_strview res;
    size_t cpath_sz = path.len + 1u;
    char* cpath = (char*)kr_xmalloc(cpath_sz);
    if (path.len > 0) memcpy(cpath, path.ptr, path.len);
    cpath[path.len] = '\0';

    FILE* f = fopen(cpath, "rb");
    kr_free(cpath, cpath_sz);
    if (!f) {
        res.is_ok = false;
        res.u.err = kr_strview_lit("could not open file", 19);
        return res;
    }
    if (fseek(f, 0, SEEK_END) != 0) {
        fclose(f);
        res.is_ok = false;
        res.u.err = kr_strview_lit("could not seek file", 19);
        return res;
    }
    long fsize = ftell(f);
    if (fsize < 0) {
        fclose(f);
        res.is_ok = false;
        res.u.err = kr_strview_lit("could not determine file size", 29);
        return res;
    }
    rewind(f);

    size_t sz = (size_t)fsize;
    KrStr s;
    s.len = sz;
    s.cap = sz;
    if (sz == 0) {
        s.ptr = NULL;
    } else {
        s.ptr = (uint8_t*)kr_xmalloc(sz);
        size_t got = fread(s.ptr, 1, sz, f);
        if (got != sz && ferror(f)) {
            fclose(f);
            kr_str_drop(&s);
            res.is_ok = false;
            res.u.err = kr_strview_lit("error reading file", 18);
            return res;
        }
        s.len = got;
    }
    fclose(f);
    res.is_ok = true;
    res.u.ok = s;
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
 * Integers up to 64 bits use `(x * mul + add) >> 64` with 128-bit random `mul`
 * and `add`, then a fixed mixing step. Any two integers chosen without knowing
 * `mul` and `add` are no more likely to share a slot than two random numbers.
 * This is about twice as fast as SipHash for maps with integer keys.
 * ============================================================================ */

typedef struct KrHashKeys {
    uint64_t sip[2];
    kr_u128 int_mul;
    kr_u128 int_add;
} KrHashKeys;

static KrHashKeys kr_hash_keys;

#if defined(__APPLE__)
/* `_POSIX_C_SOURCE` hides this declaration in <stdlib.h>. */
extern void arc4random_buf(void* buf, size_t nbytes);
#endif

KR_UNUSED static bool kr_random_from_device(uint8_t* out, size_t len) {
    FILE* f = fopen("/dev/urandom", "rb");
    if (!f) return false;
    setvbuf(f, NULL, _IONBF, 0);
    size_t got = fread(out, 1, len, f);
    fclose(f);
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
        kr_panic("could not read random bytes from the operating system");
    }
#endif
}

__attribute__((constructor)) static void kr_hash_keys_init(void) {
    uint8_t raw[sizeof(kr_hash_keys)];
    kr_random_bytes(raw, sizeof(raw));
    memcpy(&kr_hash_keys, raw, sizeof(raw));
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

KR_UNUSED static inline KrSip kr_sip_start(void) {
    KrSip s;
    s.v0 = kr_hash_keys.sip[0] ^ 0x736f6d6570736575ULL;
    s.v1 = kr_hash_keys.sip[1] ^ 0x646f72616e646f6dULL;
    s.v2 = kr_hash_keys.sip[0] ^ 0x6c7967656e657261ULL;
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

KR_UNUSED static inline uint64_t kr_hash_bytes(const uint8_t* data, size_t len) {
    KrSip s = kr_sip_start();
    size_t left = len;
    while (left >= 8u) {
        kr_sip_add(&s, kr_load_le64(data));
        data += 8;
        left -= 8u;
    }
    return kr_sip_finish(&s, (uint64_t)len << 56 | kr_load_le_tail(data, left));
}

KR_UNUSED static inline uint64_t kr_hash_u64(uint64_t x) {
    x = (uint64_t)((kr_hash_keys.int_mul * x + kr_hash_keys.int_add) >> 64);
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    x *= 0xc4ceb9fe1a85ec53ULL;
    x ^= x >> 33;
    return x;
}

KR_UNUSED static inline uint64_t kr_hash_u128(kr_u128 x) {
    KrSip s = kr_sip_start();
    kr_sip_add(&s, (uint64_t)x);
    kr_sip_add(&s, (uint64_t)(x >> 64));
    return kr_sip_finish(&s, (uint64_t)16 << 56);
}

/* ============================================================================
 * Checked Division / Remainder & Saturating Float-to-Int Cast Helpers
 * ============================================================================ */

KR_UNUSED static inline int8_t kr_div_i8(int8_t a, int8_t b) {
    if (b == 0) kr_panic("division by zero");
    if (a == INT8_MIN && b == -1) kr_panic("integer overflow in division");
    return (int8_t)(a / b);
}

KR_UNUSED static inline int8_t kr_rem_i8(int8_t a, int8_t b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == INT8_MIN && b == -1) kr_panic("integer overflow in remainder");
    return (int8_t)(a % b);
}

KR_UNUSED static inline int16_t kr_div_i16(int16_t a, int16_t b) {
    if (b == 0) kr_panic("division by zero");
    if (a == INT16_MIN && b == -1) kr_panic("integer overflow in division");
    return (int16_t)(a / b);
}

KR_UNUSED static inline int16_t kr_rem_i16(int16_t a, int16_t b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == INT16_MIN && b == -1) kr_panic("integer overflow in remainder");
    return (int16_t)(a % b);
}

KR_UNUSED static inline int32_t kr_div_i32(int32_t a, int32_t b) {
    if (b == 0) kr_panic("division by zero");
    if (a == INT32_MIN && b == -1) kr_panic("integer overflow in division");
    return a / b;
}

KR_UNUSED static inline int32_t kr_rem_i32(int32_t a, int32_t b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == INT32_MIN && b == -1) kr_panic("integer overflow in remainder");
    return a % b;
}

KR_UNUSED static inline int64_t kr_div_i64(int64_t a, int64_t b) {
    if (b == 0) kr_panic("division by zero");
    if (a == INT64_MIN && b == -1) kr_panic("integer overflow in division");
    return a / b;
}

KR_UNUSED static inline int64_t kr_rem_i64(int64_t a, int64_t b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == INT64_MIN && b == -1) kr_panic("integer overflow in remainder");
    return a % b;
}

KR_UNUSED static inline ptrdiff_t kr_div_isize(ptrdiff_t a, ptrdiff_t b) {
    if (b == 0) kr_panic("division by zero");
    if (a == PTRDIFF_MIN && b == -1) kr_panic("integer overflow in division");
    return a / b;
}

KR_UNUSED static inline ptrdiff_t kr_rem_isize(ptrdiff_t a, ptrdiff_t b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == PTRDIFF_MIN && b == -1) kr_panic("integer overflow in remainder");
    return a % b;
}

KR_UNUSED static inline kr_i128 kr_div_i128(kr_i128 a, kr_i128 b) {
    if (b == 0) kr_panic("division by zero");
    if (a == KR_I128_MIN && b == -1) kr_panic("integer overflow in division");
    return a / b;
}

KR_UNUSED static inline kr_i128 kr_rem_i128(kr_i128 a, kr_i128 b) {
    if (b == 0) kr_panic("remainder by zero");
    if (a == KR_I128_MIN && b == -1) kr_panic("integer overflow in remainder");
    return a % b;
}

KR_UNUSED static inline uint64_t kr_div_u64(uint64_t a, uint64_t b) {
    if (b == 0) kr_panic("division by zero");
    return a / b;
}

KR_UNUSED static inline uint64_t kr_rem_u64(uint64_t a, uint64_t b) {
    if (b == 0) kr_panic("remainder by zero");
    return a % b;
}

KR_UNUSED static inline kr_u128 kr_div_u128(kr_u128 a, kr_u128 b) {
    if (b == 0) kr_panic("division by zero");
    return a / b;
}

KR_UNUSED static inline kr_u128 kr_rem_u128(kr_u128 a, kr_u128 b) {
    if (b == 0) kr_panic("remainder by zero");
    return a % b;
}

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

KR_UNUSED static inline kr_i128 kr_f64_to_i128(double v) {
    if (isnan(v)) return 0;
    if (v <= -0x1p127) return KR_I128_MIN;
    if (v >= 0x1p127) return KR_I128_MAX;
    return (kr_i128)v;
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

KR_UNUSED static inline kr_u128 kr_f64_to_u128(double v) {
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 0x1p128) return KR_U128_MAX;
    return (kr_u128)v;
}

/* ============================================================================
 * Printing Helpers (space-separated values + newline)
 * ============================================================================ */

KR_UNUSED static void kr_print_u128(kr_u128 v) {
    char buf[48];
    int pos = 0;
    if (v == 0) {
        putchar('0');
        return;
    }
    while (v > 0) {
        buf[pos++] = (char)('0' + (int)(v % 10));
        v /= 10;
    }
    while (pos > 0) putchar(buf[--pos]);
}

KR_UNUSED static void kr_print_i128(kr_i128 v) {
    if (v < 0) {
        putchar('-');
        kr_u128 mag = (kr_u128)(-(v + 1)) + 1;
        kr_print_u128(mag);
    } else {
        kr_print_u128((kr_u128)v);
    }
}

KR_UNUSED static void kr_print_char(uint32_t cp) {
    uint8_t utf8[4];
    size_t n = 0;
    if (cp <= 0x7Fu) {
        utf8[n++] = (uint8_t)cp;
    } else if (cp <= 0x7FFu) {
        utf8[n++] = (uint8_t)(0xC0u | (cp >> 6));
        utf8[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    } else if (cp <= 0xFFFFu) {
        utf8[n++] = (uint8_t)(0xE0u | (cp >> 12));
        utf8[n++] = (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu));
        utf8[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    } else {
        utf8[n++] = (uint8_t)(0xF0u | (cp >> 18));
        utf8[n++] = (uint8_t)(0x80u | ((cp >> 12) & 0x3Fu));
        utf8[n++] = (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu));
        utf8[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    }
    fwrite(utf8, 1, n, stdout);
}

KR_UNUSED static inline void kr_print_strview(KrStrView v) {
    if (v.len > 0) fwrite(v.ptr, 1, v.len, stdout);
}

KR_UNUSED static inline void kr_print_str(KrStr s) {
    if (s.len > 0) fwrite(s.ptr, 1, s.len, stdout);
}

KR_UNUSED static inline void kr_print_bool(bool b) {
    fputs(b ? "true" : "false", stdout);
}

KR_UNUSED static void kr_strip_trailing_zeros(char* buf) {
    char* dot = strchr(buf, '.');
    if (!dot) return;
    char* end = buf + strlen(buf);
    while (end > dot + 1 && end[-1] == '0') end--;
    if (end > dot && end[-1] == '.') end--;
    *end = '\0';
}

KR_UNUSED static void kr_print_f32(float v) {
    if (isnan(v)) {
        fputs("nan", stdout);
        return;
    }
    if (isinf(v)) {
        fputs(v < 0 ? "-inf" : "inf", stdout);
        return;
    }
    char buf[64];
    int best_p = 9;
    for (int p = 1; p <= 9; p++) {
        snprintf(buf, sizeof(buf), "%.*g", p, (double)v);
        if (strtof(buf, NULL) == v) {
            best_p = p;
            break;
        }
    }
    float av = fabsf(v);
    if (av >= 1e-5f && av < 1e8f && (strchr(buf, 'e') != NULL || strchr(buf, 'E') != NULL)) {
        if (av >= 1.0f) {
            char cand[64];
            for (int p = best_p + 1; p <= 9; p++) {
                snprintf(cand, sizeof(cand), "%.*g", p, (double)v);
                if (strchr(cand, 'e') == NULL && strchr(cand, 'E') == NULL && strtof(cand, NULL) == v) {
                    fputs(cand, stdout);
                    return;
                }
            }
        } else {
            char cand[64];
            snprintf(cand, sizeof(cand), "%.*f", 4 + best_p, (double)v);
            kr_strip_trailing_zeros(cand);
            if (strtof(cand, NULL) == v) {
                fputs(cand, stdout);
                return;
            }
        }
    }
    fputs(buf, stdout);
}

KR_UNUSED static void kr_print_f64(double v) {
    if (isnan(v)) {
        fputs("nan", stdout);
        return;
    }
    if (isinf(v)) {
        fputs(v < 0 ? "-inf" : "inf", stdout);
        return;
    }
    char buf[64];
    int best_p = 17;
    for (int p = 1; p <= 17; p++) {
        snprintf(buf, sizeof(buf), "%.*g", p, v);
        if (strtod(buf, NULL) == v) {
            best_p = p;
            break;
        }
    }
    double av = fabs(v);
    if (av >= 1e-5 && av < 1e16 && (strchr(buf, 'e') != NULL || strchr(buf, 'E') != NULL)) {
        if (av >= 1.0) {
            char cand[64];
            for (int p = best_p + 1; p <= 16; p++) {
                snprintf(cand, sizeof(cand), "%.*g", p, v);
                if (strchr(cand, 'e') == NULL && strchr(cand, 'E') == NULL && strtod(cand, NULL) == v) {
                    fputs(cand, stdout);
                    return;
                }
            }
        } else {
            char cand[64];
            snprintf(cand, sizeof(cand), "%.*f", 4 + best_p, v);
            kr_strip_trailing_zeros(cand);
            if (strtod(cand, NULL) == v) {
                fputs(cand, stdout);
                return;
            }
        }
    }
    fputs(buf, stdout);
}
"#;

#[cfg(test)]
mod tests {
    use super::KRAKEN_RUNTIME_H;
    use std::fs;
    use std::hash::{DefaultHasher, Hasher};
    use std::path::PathBuf;
    use std::process::Command;

    const SANITIZE: &[&str] = &[
        "-O1",
        "-g",
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=undefined",
        "-fno-omit-frame-pointer",
    ];

    /// A temporary folder that is removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("kraken_rt_{name}_{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("kraken_rt.h"), KRAKEN_RUNTIME_H).unwrap();
            TempDir(dir)
        }

        /// Compiles a C test against the runtime and returns the program's path.
        fn build(&self, name: &str, source: &str, flags: &[&str]) -> PathBuf {
            let c_path = self.0.join(format!("{name}.c"));
            let bin = self.0.join(name);
            fs::write(&c_path, source).unwrap();
            let out = Command::new("clang")
                .args(["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror"])
                .args(flags)
                .arg("-o")
                .arg(&bin)
                .arg(&c_path)
                .arg("-lm")
                .output()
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

    fn run(bin: &PathBuf, args: &[&str]) -> String {
        let out = Command::new(bin).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{} {args:?} failed:\n{}",
            bin.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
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

        // The keys that `hash_test vectors` sets.
        const MUL: u128 = 0x9e3779b97f4a7c15_f39cc0605cedc835;
        const ADD: u128 = 0x8000000000000000_ffffffffffffffff;
        let int_hash = |x: u64| {
            let mut h = (MUL.wrapping_mul(x.into()).wrapping_add(ADD) >> 64) as u64;
            h = (h ^ (h >> 33)).wrapping_mul(0xff51afd7ed558ccd);
            h = (h ^ (h >> 33)).wrapping_mul(0xc4ceb9fe1a85ec53);
            format!("{:016x}\n", h ^ (h >> 33))
        };
        // `DefaultHasher::new()` is SipHash-1-3 with an all-zero key.
        let sip = |bytes: &[u8]| {
            let mut h = DefaultHasher::new();
            h.write(bytes);
            format!("{:016x}\n", h.finish())
        };
        let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 200) as u8).collect();
        let mut expected: String = (0..=64).map(|len| sip(&data[..len])).collect();
        expected += &int_hash(0);
        expected += &int_hash(0x0123456789abcdef);
        expected += &int_hash(-1_i64 as u64);
        expected += &sip(&0x0123456789abcdef_fedcba9876543210_u128.to_le_bytes());

        for bin in [&fast, &checked] {
            assert_eq!(run(bin, &["vectors"]), expected);
            assert_ne!(run(bin, &["key"]), run(bin, &["key"]), "two runs used the same keys");
            run(bin, &["attack"]);
        }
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

        let tokens = crate::lexer::lex(&src).unwrap();
        let program = crate::parser::parse(&tokens).unwrap();
        let registry = crate::checker::check(&program).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let module = crate::ir::lower(&program, &registry);
        let c_src = crate::codegen_c::emit_c(&module, &registry);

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
