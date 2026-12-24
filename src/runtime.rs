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

/* Reads a view as a `str`. The result doesn't own the text, so it must never be dropped. */
KR_UNUSED static inline KrStr kr_view_as_str(KrStrView v) {
    return (KrStr){.ptr = (uint8_t*)v.ptr, .len = v.len, .cap = 0};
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
 * Hashing (FNV-1a 64-bit) for Maps
 * ============================================================================ */

KR_UNUSED static inline uint64_t kr_hash_bytes(const uint8_t* data, size_t len) {
    uint64_t h = 14695981039346656037ULL;
    for (size_t i = 0; i < len; i++) {
        h ^= (uint64_t)data[i];
        h *= 1099511628211ULL;
    }
    return h;
}

KR_UNUSED static inline uint64_t kr_hash_u64(uint64_t x) {
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    x *= 0xc4ceb9fe1a85ec53ULL;
    x ^= x >> 33;
    return x;
}

KR_UNUSED static inline uint64_t kr_hash_u128(kr_u128 x) {
    uint64_t lo = (uint64_t)x;
    uint64_t hi = (uint64_t)(x >> 64);
    return kr_hash_u64(lo ^ kr_hash_u64(hi));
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
