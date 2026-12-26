/* ============================================================================
 * std/bytes: hex, base64 and SHA-256
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs that use the module get it.
 *
 * Bytes come in as a `KrStrView` and go out as a `KrStr`. A `[u8]` has the same
 * three fields as a `KrStr`, so it can take over the memory without a copy.
 * ============================================================================ */
#ifndef KR_STD_BYTES
#define KR_STD_BYTES

#include <stdatomic.h>
#if defined(__x86_64__)
#include <cpuid.h>
#elif defined(__linux__)
#include <sys/auxv.h>
#endif

KR_UNUSED static KrStr kr_bytes_new(size_t len) {
    KrStr out = {NULL, len, len};
    if (len > 0) out.ptr = (uint8_t*)kr_xmalloc(len);
    return out;
}

/* ---- Hex ---- */

KR_UNUSED static KrStr kr_hex_encode(KrStrView data) {
    static const char digits[] = "0123456789abcdef";
    if (data.len > SIZE_MAX / 2u) kr_fatal("out of memory");
    KrStr out = kr_bytes_new(data.len * 2u);
    for (size_t i = 0; i < data.len; i++) {
        out.ptr[i * 2u] = (uint8_t)digits[data.ptr[i] >> 4];
        out.ptr[i * 2u + 1u] = (uint8_t)digits[data.ptr[i] & 15u];
    }
    return out;
}

/* 0 to 15, or 16 for a byte that is not a hex digit. */
KR_UNUSED static inline uint8_t kr_hex_value(uint8_t c) {
    if (c >= '0' && c <= '9') return (uint8_t)(c - '0');
    c = (uint8_t)(c | 32u);
    if (c >= 'a' && c <= 'f') return (uint8_t)(c - 'a' + 10);
    return 16u;
}

/* Reads small and capital letters. False, with an empty `out`, if the text is not
 * hex or has an odd length. */
KR_UNUSED static bool kr_hex_decode(KrStrView text, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    if (text.len % 2u != 0) return false;
    KrStr bytes = kr_bytes_new(text.len / 2u);
    uint8_t wrong = 0;
    for (size_t i = 0; i < bytes.len; i++) {
        uint8_t high = kr_hex_value(text.ptr[i * 2u]);
        uint8_t low = kr_hex_value(text.ptr[i * 2u + 1u]);
        wrong |= (uint8_t)((high | low) & 16u);
        bytes.ptr[i] = (uint8_t)((high << 4) | low);
    }
    if (wrong != 0) {
        kr_str_drop(&bytes);
        return false;
    }
    *out = bytes;
    return true;
}

/* ---- Base64 (RFC 4648) ----
 *
 * The normal kind uses + and / and ends with = signs. The `url` kind is safe in
 * links and file names: it uses - and _ and has no = signs. */

KR_UNUSED static KrStr kr_base64_encode(KrStrView data, bool url) {
    static const char normal_set[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    static const char url_set[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const char* set = url ? url_set : normal_set;
    size_t groups = data.len / 3u;
    size_t rest = data.len % 3u;
    if (groups >= SIZE_MAX / 4u) kr_fatal("out of memory");
    size_t tail = rest == 0 ? 0u : url ? rest + 1u : 4u;
    KrStr out = kr_bytes_new(groups * 4u + tail);
    const uint8_t* in = data.ptr;
    uint8_t* to = out.ptr;
    for (size_t i = 0; i < groups; i++, in += 3, to += 4) {
        uint32_t bits = (uint32_t)in[0] << 16 | (uint32_t)in[1] << 8 | in[2];
        to[0] = (uint8_t)set[bits >> 18];
        to[1] = (uint8_t)set[bits >> 12 & 63u];
        to[2] = (uint8_t)set[bits >> 6 & 63u];
        to[3] = (uint8_t)set[bits & 63u];
    }
    if (rest > 0) {
        uint32_t bits = (uint32_t)in[0] << 16 | (rest == 2 ? (uint32_t)in[1] << 8 : 0u);
        to[0] = (uint8_t)set[bits >> 18];
        to[1] = (uint8_t)set[bits >> 12 & 63u];
        if (rest == 2) to[2] = (uint8_t)set[bits >> 6 & 63u];
        for (size_t i = rest + 1u; i < tail; i++) to[i] = '=';
    }
    return out;
}

/* 0 to 63, or 64 for a byte that is not allowed. */
KR_UNUSED static inline uint32_t kr_base64_value(uint8_t c, bool url) {
    if (c >= 'A' && c <= 'Z') return (uint32_t)(c - 'A');
    if (c >= 'a' && c <= 'z') return (uint32_t)(c - 'a') + 26u;
    if (c >= '0' && c <= '9') return (uint32_t)(c - '0') + 52u;
    if (c == (url ? '-' : '+')) return 62u;
    if (c == (url ? '_' : '/')) return 63u;
    return 64u;
}

/* Reads exactly what `kr_base64_encode` writes, so every value has one spelling.
 * Missing or extra = signs, spaces, line breaks and left-over bits are errors.
 * False, with an empty `out`, on an error. */
KR_UNUSED static bool kr_base64_decode(KrStrView text, bool url, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    size_t len = text.len;
    if (!url && len > 0) {
        if (len % 4u != 0) return false;
        if (text.ptr[len - 1u] == '=') len--;
        if (text.ptr[len - 1u] == '=') len--;
    }
    size_t rest = len % 4u;
    if (rest == 1) return false;
    KrStr bytes = kr_bytes_new(len / 4u * 3u + (rest == 0 ? 0u : rest - 1u));
    const uint8_t* in = text.ptr;
    uint8_t* to = bytes.ptr;
    uint32_t wrong = 0;
    for (size_t i = 0; i < len / 4u; i++, in += 4, to += 3) {
        uint32_t a = kr_base64_value(in[0], url);
        uint32_t b = kr_base64_value(in[1], url);
        uint32_t c = kr_base64_value(in[2], url);
        uint32_t d = kr_base64_value(in[3], url);
        wrong |= (a | b | c | d) & 64u;
        uint32_t bits = a << 18 | b << 12 | c << 6 | d;
        to[0] = (uint8_t)(bits >> 16);
        to[1] = (uint8_t)(bits >> 8);
        to[2] = (uint8_t)bits;
    }
    if (rest > 0) {
        uint32_t a = kr_base64_value(in[0], url);
        uint32_t b = kr_base64_value(in[1], url);
        uint32_t c = rest == 3 ? kr_base64_value(in[2], url) : 0u;
        wrong |= (a | b | c) & 64u;
        uint32_t bits = a << 18 | b << 12 | c << 6;
        to[0] = (uint8_t)(bits >> 16);
        if (rest == 3) to[1] = (uint8_t)(bits >> 8);
        wrong |= bits & (rest == 3 ? 0xFFu : 0xFFFFu);
    }
    if (wrong != 0) {
        kr_str_drop(&bytes);
        return false;
    }
    *out = bytes;
    return true;
}

/* ---- SHA-256 (FIPS 180-4) ----
 *
 *     KrSha256 h = kr_sha256_start();
 *     kr_sha256_add(&h, part);          any number of times
 *     kr_sha256_finish(&h, hash);       writes 32 bytes; `h` is used up */

typedef struct KrSha256 {
    uint32_t state[8];
    uint64_t len; /* bytes added so far */
    uint8_t block[64];
} KrSha256;

KR_UNUSED static KrSha256 kr_sha256_start(void) {
    return (KrSha256){.state = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au, 0x510e527fu,
                                0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u}};
}

KR_UNUSED static inline uint32_t kr_rotr32(uint32_t x, unsigned r) {
    return x >> r | x << (32u - r);
}

KR_UNUSED static const uint32_t kr_sha256_numbers[64] = {
    0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u,
    0xab1c5ed5u, 0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu,
    0x9bdc06a7u, 0xc19bf174u, 0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu,
    0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau, 0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u,
    0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u, 0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu,
    0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u, 0xa2bfe8a1u, 0xa81a664bu,
    0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u, 0x19a4c116u,
    0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
    0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u,
    0xc67178f2u};

KR_UNUSED static void kr_sha256_blocks_plain(uint32_t state[8], const uint8_t* p, size_t count) {
    for (; count > 0; count--, p += 64) {
        uint32_t w[64];
        for (size_t i = 0; i < 16; i++) {
            w[i] = (uint32_t)p[i * 4u] << 24 | (uint32_t)p[i * 4u + 1u] << 16 |
                   (uint32_t)p[i * 4u + 2u] << 8 | p[i * 4u + 3u];
        }
        for (size_t i = 16; i < 64; i++) {
            uint32_t a = w[i - 15u];
            uint32_t b = w[i - 2u];
            w[i] = w[i - 16u] + (kr_rotr32(a, 7) ^ kr_rotr32(a, 18) ^ a >> 3) + w[i - 7u] +
                   (kr_rotr32(b, 17) ^ kr_rotr32(b, 19) ^ b >> 10);
        }
        uint32_t s[8];
        memcpy(s, state, sizeof(s));
        for (size_t i = 0; i < 64; i++) {
            uint32_t t1 = s[7] + (kr_rotr32(s[4], 6) ^ kr_rotr32(s[4], 11) ^ kr_rotr32(s[4], 25)) +
                          ((s[4] & s[5]) ^ (~s[4] & s[6])) + kr_sha256_numbers[i] + w[i];
            uint32_t t2 = (kr_rotr32(s[0], 2) ^ kr_rotr32(s[0], 13) ^ kr_rotr32(s[0], 22)) +
                          ((s[0] & s[1]) ^ (s[0] & s[2]) ^ (s[1] & s[2]));
            s[7] = s[6];
            s[6] = s[5];
            s[5] = s[4];
            s[4] = s[3] + t1;
            s[3] = s[2];
            s[2] = s[1];
            s[1] = s[0];
            s[0] = t1 + t2;
        }
        for (size_t i = 0; i < 8; i++) state[i] += s[i];
    }
}

/* ---- With the processor's own instructions for SHA-256 ----
 *
 * All 64-bit ARM processors of Apple and most others have them, and x86-64 processors since
 * about 2017 (AMD) or 2019 (Intel). The program finds out when it runs.
 *
 * Each of these works on four numbers at once. ARM keeps the state as `abcd` and `efgh`, and
 * x86-64 as `feba` and `hgdc`. */

#if (defined(__aarch64__) && (defined(__APPLE__) || defined(__linux__))) || defined(__x86_64__)
#define KR_SHA256_FAST 1

typedef uint32_t KrFour __attribute__((vector_size(16)));

#if defined(__aarch64__)
#define KR_SHA256_CODE KR_UNUSED static inline

KR_UNUSED static bool kr_sha256_look(void) {
#if defined(__APPLE__)
    return true;
#else
    return (getauxval(AT_HWCAP) & 1ul << 6) != 0; /* HWCAP_SHA2 */
#endif
}

/* Four of the 64 rounds. */
KR_SHA256_CODE void kr_sha256_rounds(KrFour s[2], KrFour w) {
    KrFour abcd = s[0];
    __asm__(".arch_extension sha2\n\tsha256h %q0, %q1, %2.4s" : "+w"(s[0]) : "w"(s[1]), "w"(w));
    __asm__(".arch_extension sha2\n\tsha256h2 %q0, %q1, %2.4s" : "+w"(s[1]) : "w"(abcd), "w"(w));
}

/* The next four words, from the last 16. */
KR_SHA256_CODE KrFour kr_sha256_next(KrFour a, KrFour b, KrFour c, KrFour d) {
    __asm__(".arch_extension sha2\n\tsha256su0 %0.4s, %1.4s" : "+w"(a) : "w"(b));
    __asm__(".arch_extension sha2\n\tsha256su1 %0.4s, %1.4s, %2.4s" : "+w"(a) : "w"(c), "w"(d));
    return a;
}

KR_SHA256_CODE void kr_sha256_load(KrFour s[2], const uint32_t from[8]) { memcpy(s, from, 32); }
KR_SHA256_CODE void kr_sha256_store(uint32_t to[8], const KrFour s[2]) { memcpy(to, s, 32); }

#else
#define KR_SHA256_CODE KR_UNUSED __attribute__((target("sha,sse4.1"))) static inline
typedef int KrFourInts __attribute__((vector_size(16)));

KR_UNUSED static bool kr_sha256_look(void) {
    unsigned a, b, c, d;
    if (!__get_cpuid(1, &a, &b, &c, &d) || (c & bit_SSE4_1) == 0) return false;
    return __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b & 1u << 29) != 0; /* SHA */
}

KR_SHA256_CODE void kr_sha256_rounds(KrFour s[2], KrFour w) {
    s[1] = (KrFour)__builtin_ia32_sha256rnds2((KrFourInts)s[1], (KrFourInts)s[0], (KrFourInts)w);
    w = (KrFour){w[2], w[3], w[2], w[3]};
    s[0] = (KrFour)__builtin_ia32_sha256rnds2((KrFourInts)s[0], (KrFourInts)s[1], (KrFourInts)w);
}

KR_SHA256_CODE KrFour kr_sha256_next(KrFour a, KrFour b, KrFour c, KrFour d) {
    KrFour sum = (KrFour)__builtin_ia32_sha256msg1((KrFourInts)a, (KrFourInts)b);
    sum += (KrFour){c[1], c[2], c[3], d[0]};
    return (KrFour)__builtin_ia32_sha256msg2((KrFourInts)sum, (KrFourInts)d);
}

KR_SHA256_CODE void kr_sha256_load(KrFour s[2], const uint32_t from[8]) {
    s[0] = (KrFour){from[5], from[4], from[1], from[0]};
    s[1] = (KrFour){from[7], from[6], from[3], from[2]};
}

KR_SHA256_CODE void kr_sha256_store(uint32_t to[8], const KrFour s[2]) {
    const uint32_t all[8] = {s[0][3], s[0][2], s[1][3], s[1][2], s[0][1], s[0][0], s[1][1], s[1][0]};
    memcpy(to, all, sizeof(all));
}
#endif

KR_SHA256_CODE void kr_sha256_blocks_fast(uint32_t state[8], const uint8_t* p, size_t count) {
    KrFour s[2];
    kr_sha256_load(s, state);
    for (; count > 0; count--, p += 64) {
        const KrFour before[2] = {s[0], s[1]};
        KrFour w[4];
        memcpy(w, p, sizeof(w));
        for (size_t i = 0; i < 16; i++) w[i / 4u][i % 4u] = __builtin_bswap32(w[i / 4u][i % 4u]);
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 16; i++) {
            KrFour numbers;
            memcpy(&numbers, kr_sha256_numbers + i * 4u, sizeof(numbers));
            kr_sha256_rounds(s, w[i % 4u] + numbers);
            if (i < 12) w[i % 4u] = kr_sha256_next(w[i % 4u], w[(i + 1u) % 4u], w[(i + 2u) % 4u], w[(i + 3u) % 4u]);
        }
        s[0] += before[0];
        s[1] += before[1];
    }
    kr_sha256_store(state, s);
}
#endif

/* Works `count` blocks of 64 bytes into the state. */
KR_UNUSED static void kr_sha256_blocks(uint32_t state[8], const uint8_t* p, size_t count) {
#if defined(KR_SHA256_FAST)
    static atomic_int fast; /* 0 until somebody has looked, then 1 for no and 2 for yes */
    int known = atomic_load_explicit(&fast, memory_order_relaxed);
    if (known == 0) {
        known = kr_sha256_look() ? 2 : 1;
        atomic_store_explicit(&fast, known, memory_order_relaxed);
    }
    if (known == 2) {
        kr_sha256_blocks_fast(state, p, count);
        return;
    }
#endif
    kr_sha256_blocks_plain(state, p, count);
}

KR_UNUSED static void kr_sha256_add(KrSha256* h, KrStrView data) {
    if (data.len == 0) return;
    const uint8_t* p = data.ptr;
    size_t left = data.len;
    size_t used = (size_t)(h->len % 64u);
    h->len += left;
    if (used > 0) {
        size_t take = left < 64u - used ? left : 64u - used;
        memcpy(h->block + used, p, take);
        p += take;
        left -= take;
        if (used + take < 64u) return;
        kr_sha256_blocks(h->state, h->block, 1);
    }
    kr_sha256_blocks(h->state, p, left / 64u);
    memcpy(h->block, p + left / 64u * 64u, left % 64u);
}

KR_UNUSED static void kr_sha256_finish(KrSha256* h, uint8_t out[32]) {
    size_t used = (size_t)(h->len % 64u);
    h->block[used++] = 0x80u;
    if (used > 56u) {
        memset(h->block + used, 0, 64u - used);
        kr_sha256_blocks(h->state, h->block, 1);
        used = 0;
    }
    memset(h->block + used, 0, 56u - used);
    uint64_t bits = h->len * 8u;
    for (size_t i = 0; i < 8; i++) h->block[56u + i] = (uint8_t)(bits >> (56u - i * 8u));
    kr_sha256_blocks(h->state, h->block, 1);
    for (size_t i = 0; i < 32; i++) out[i] = (uint8_t)(h->state[i / 4u] >> (24u - i % 4u * 8u));
}

KR_UNUSED static void kr_sha256(KrStrView data, uint8_t out[32]) {
    KrSha256 h = kr_sha256_start();
    kr_sha256_add(&h, data);
    kr_sha256_finish(&h, out);
}

#endif
