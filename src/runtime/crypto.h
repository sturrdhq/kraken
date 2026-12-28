/* ============================================================================
 * std/crypto: the inner loops of ChaCha20, Poly1305, argon2 and SHA-512, for many numbers at once
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs that use one of them get it.
 *
 * The code in `stdlib/crypto` works out the same, one block after the other. It does what is left over here, and
 * everything where a function here says that it did nothing.
 *
 * No jump and no address depends on a secret: there is only `+`, `^`, `*`, shifts, and shuffles that are always the same.
 * ============================================================================ */
#ifndef KR_STD_CRYPTO
#define KR_STD_CRYPTO

#include <stdatomic.h>
#if defined(__x86_64__)
#include <cpuid.h>
#elif defined(__linux__)
#include <sys/auxv.h>
#endif

/* Without AVX2, and on ARM, clang makes two vectors of 16 bytes out of each of these. A function only takes them through a
 * pointer, because the two ways hand them over differently. */
typedef uint32_t KrEight __attribute__((vector_size(32)));
typedef uint64_t KrLongs __attribute__((vector_size(32)));
typedef uint32_t KrWords __attribute__((vector_size(16)));
#define KR_CRYPTO_PART KR_UNUSED __attribute__((always_inline)) static inline
#define KR_MIXED(a, b, ...) __builtin_shufflevector(a, b, __VA_ARGS__)
/* `x` is worked out here, and the compiler doesn't put its sum together with a later one. */
#define KR_IN_ORDER(x) __asm__("" : "+r"(x))

/* x86-64 processors have AVX2, BMI and BMI2 since about 2013 (Intel) or 2015 (AMD), and the program finds out when it runs. The system
 * also has to keep the large registers of a thread while another one runs. KR_CRYPTO_PLAIN is for the tests. */
#if defined(__x86_64__) && !defined(KR_CRYPTO_PLAIN)
#define KR_CRYPTO_AVX2 __attribute__((target("avx2,bmi,bmi2"), noinline)) KR_UNUSED static

KR_UNUSED static bool kr_crypto_look(void) {
    unsigned a, b, c, d;
    if (!__get_cpuid(1, &a, &b, &c, &d) || (c & bit_OSXSAVE) == 0 || (c & bit_AVX) == 0) return false;
    unsigned kept, high;
    __asm__("xgetbv" : "=a"(kept), "=d"(high) : "c"(0));
    if ((kept & 6u) != 6u) return false;
    const unsigned all = bit_AVX2 | bit_BMI | bit_BMI2;
    return __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b & all) == all;
}

KR_UNUSED static bool kr_crypto_has_avx2(void) {
    static atomic_int found; /* 0 until somebody has looked, then 1 for no and 2 for yes */
    int known = atomic_load_explicit(&found, memory_order_relaxed);
    if (known == 0) {
        known = kr_crypto_look() ? 2 : 1;
        atomic_store_explicit(&found, known, memory_order_relaxed);
    }
    return known == 2;
}
#endif

/* ---- ChaCha20 ----
 *
 * Eight blocks side by side: `v[i]` has word `i` of each of them. x86-64 without AVX2 has room for only four, and on ARM
 * four take half as long, for a short text. */

#define KR_FOUR_TIMES _Pragma("clang loop unroll(full)") for (size_t i = 0; i < 4; i++)
/* A quarter of a step, for the four columns or diagonals. `x`, `y` and `z` are rows, and `dx`, `dy` and `dz` where they start. */
#define KR_CHACHA20_TURN(v, x, dx, y, dy, z, dz, by)                             \
    KR_FOUR_TIMES v[(x) + (i + (dx)) % 4u] += v[(y) + (i + (dy)) % 4u];          \
    KR_FOUR_TIMES v[(z) + (i + (dz)) % 4u] ^= v[(x) + (i + (dx)) % 4u];          \
    KR_FOUR_TIMES v[(z) + (i + (dz)) % 4u] = v[(z) + (i + (dz)) % 4u] << (by) | v[(z) + (i + (dz)) % 4u] >> (32 - (by))
/* `by` is 0 for the columns and 1 for the diagonals. */
#define KR_CHACHA20_HALF(v, by)                                  \
    KR_CHACHA20_TURN(v, 0, 0, 4, by, 12, 3u * (by), 16);         \
    KR_CHACHA20_TURN(v, 8, 2u * (by), 12, 3u * (by), 4, by, 12); \
    KR_CHACHA20_TURN(v, 0, 0, 4, by, 12, 3u * (by), 8);          \
    KR_CHACHA20_TURN(v, 8, 2u * (by), 12, 3u * (by), 4, by, 7)

/* Changes `count` times 256 bytes of the text, with four blocks side by side. */
KR_UNUSED __attribute__((noinline)) static void kr_chacha20_fours(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count) {
    for (; count > 0; count--, counter += 4, text += 256) {
        KrWords first[16], v[16];
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 16; i++) first[i] = (KrWords){0} + start[i];
        first[12] = (KrWords){0, 1, 2, 3} + counter;
        memcpy(v, first, sizeof(v));
        for (int round = 0; round < 10; round++) {
            KR_CHACHA20_HALF(v, 0u);
            KR_CHACHA20_HALF(v, 1u);
        }
        /* The words of a block have to be beside each other again. */
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 16; i += 4) {
            const KrWords a = v[i] + first[i], b = v[i + 1] + first[i + 1], c = v[i + 2] + first[i + 2], d = v[i + 3] + first[i + 3];
            const KrWords low = KR_MIXED(a, b, 0, 4, 1, 5), next = KR_MIXED(c, d, 0, 4, 1, 5);
            const KrWords high = KR_MIXED(a, b, 2, 6, 3, 7), last = KR_MIXED(c, d, 2, 6, 3, 7);
            const KrWords key[4] = {KR_MIXED(low, next, 0, 1, 4, 5), KR_MIXED(low, next, 2, 3, 6, 7),
                                   KR_MIXED(high, last, 0, 1, 4, 5), KR_MIXED(high, last, 2, 3, 6, 7)};
#pragma clang loop unroll(full)
            for (size_t block = 0; block < 4; block++) {
                KrWords now;
                memcpy(&now, text + block * 64u + i * 4u, sizeof(now));
                now ^= key[block];
                memcpy(text + block * 64u + i * 4u, &now, sizeof(now));
            }
        }
    }
}

/* Changes 32 bytes of the text. */
KR_CRYPTO_PART void kr_chacha20_put(uint8_t* text, const KrLongs* key) {
    KrLongs now;
    memcpy(&now, text, sizeof(now));
    now ^= *key;
    memcpy(text, &now, sizeof(now));
}

KR_CRYPTO_PART void kr_chacha20_eight(const uint32_t start[16], uint32_t counter, uint8_t* text) {
    KrEight first[16], v[16];
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) first[i] = (KrEight){0} + start[i];
    first[12] = (KrEight){0, 1, 2, 3, 4, 5, 6, 7} + counter;
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) v[i] = first[i];
    for (int round = 0; round < 10; round++) {
        KR_CHACHA20_HALF(v, 0u);
        KR_CHACHA20_HALF(v, 1u);
    }
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) v[i] += first[i];
    /* The words of a block have to be beside each other again. First four words of two blocks are in each vector. */
#pragma clang loop unroll(full)
    for (size_t half = 0; half < 2; half++) {
        KrLongs four[2][4];
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 2; i++) {
            const KrEight* w = v + half * 8u + i * 4u;
            const KrLongs low = (KrLongs)KR_MIXED(w[0], w[1], 0, 8, 1, 9, 4, 12, 5, 13);
            const KrLongs next = (KrLongs)KR_MIXED(w[2], w[3], 0, 8, 1, 9, 4, 12, 5, 13);
            const KrLongs high = (KrLongs)KR_MIXED(w[0], w[1], 2, 10, 3, 11, 6, 14, 7, 15);
            const KrLongs last = (KrLongs)KR_MIXED(w[2], w[3], 2, 10, 3, 11, 6, 14, 7, 15);
            four[i][0] = KR_MIXED(low, next, 0, 4, 2, 6);
            four[i][1] = KR_MIXED(low, next, 1, 5, 3, 7);
            four[i][2] = KR_MIXED(high, last, 0, 4, 2, 6);
            four[i][3] = KR_MIXED(high, last, 1, 5, 3, 7);
        }
#pragma clang loop unroll(full)
        for (size_t block = 0; block < 4; block++) {
            const KrLongs one = KR_MIXED(four[0][block], four[1][block], 0, 1, 4, 5);
            const KrLongs other = KR_MIXED(four[0][block], four[1][block], 2, 3, 6, 7);
            kr_chacha20_put(text + block * 64u + half * 32u, &one);
            kr_chacha20_put(text + (block + 4u) * 64u + half * 32u, &other);
        }
    }
}

#if defined(KR_CRYPTO_AVX2)
KR_CRYPTO_AVX2 void kr_chacha20_avx2(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count) {
    for (; count > 0; count--, counter += 8, text += 512) kr_chacha20_eight(start, counter, text);
}
#elif !defined(__x86_64__)
KR_UNUSED __attribute__((noinline)) static void kr_chacha20_plain(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count) {
    for (; count > 0; count--, counter += 8, text += 512) kr_chacha20_eight(start, counter, text);
}
#endif

/* Changes at least `len` bytes of the text, and at most up to the next multiple of 512. */
KR_UNUSED static void kr_chacha20_change(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t len) {
#if defined(KR_CRYPTO_AVX2)
    if (kr_crypto_has_avx2()) {
        kr_chacha20_avx2(start, counter, text, (len + 511u) / 512u);
        return;
    }
#endif
#if defined(__x86_64__)
    kr_chacha20_fours(start, counter, text, (len + 255u) / 256u);
#else
    const size_t fours = (len + 255u) / 256u;
    if (fours > 1) kr_chacha20_plain(start, counter, text, fours / 2u);
    if (fours % 2u == 1) kr_chacha20_fours(start, counter + (uint32_t)(fours / 2u) * 8u, text + fours / 2u * 512u, 1);
#endif
}

/* The first block of the key stream, which is for the tag, and enough of the next seven for a text of `len` bytes. */
KR_UNUSED static void kr_chacha20_first(const uint32_t start[16], uint64_t key[64], size_t len) {
    memset(key, 0, 512);
    kr_chacha20_change(start, 0, (uint8_t*)key, len < 448 ? len + 64u : 512);
}

/* Changes the text of `len` bytes from `from` to `to`. The library never asks for more than there is. */
KR_UNUSED static void kr_chacha20_xor(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t len, size_t from, size_t to) {
    if (KR_UNLIKELY(from > to || to > len)) __builtin_trap();
    const size_t rest = (to - from) % 512u, full = to - from - rest;
    text += from;
    if (full > 0) kr_chacha20_change(start, counter, text, full);
    if (rest == 0) return;
    uint8_t last[512] = {0};
    memcpy(last, text + full, rest);
    kr_chacha20_change(start, counter + (uint32_t)(full / 64u), last, rest);
    memcpy(text + full, last, rest);
}

/* ---- Poly1305 ----
 *
 * The sum is `h = (h + block) * r` for each block of 16 bytes, without whole multiples of 2^130 - 5. Eight blocks at once
 * are `h = (h + first) * r^8 + second * r^7 + ..`. Each number of 130 bits is five parts of 26 bits here, so that nothing
 * goes over in a multiplication, and `h[i]` has part `i` of four such numbers. */

/* A power of `r`, or four of them, and five times each part: what goes over 2^130 comes back in at the bottom like that. */
typedef struct KrPolyPower {
    KrWords r[5], s[5];
} KrPolyPower;

/* `sum += a * b`. clang would take the numbers apart and multiply them one by one on ARM. */
KR_CRYPTO_PART void kr_poly1305_add(KrLongs* sum, const KrWords* a, const KrWords* b) {
#if defined(__aarch64__)
    typedef uint64_t Two __attribute__((vector_size(16)));
    Two low = KR_MIXED(*sum, *sum, 0, 1), high = KR_MIXED(*sum, *sum, 2, 3);
    __asm__("umlal %0.2d, %1.2s, %2.2s" : "+w"(low) : "w"(*a), "w"(*b));
    __asm__("umlal2 %0.2d, %1.4s, %2.4s" : "+w"(high) : "w"(*a), "w"(*b));
    *sum = KR_MIXED(low, high, 0, 1, 2, 3);
#else
    *sum += __builtin_convertvector(*a, KrLongs) * __builtin_convertvector(*b, KrLongs);
#endif
}

KR_CRYPTO_PART void kr_poly1305_times(KrLongs h[5], const KrPolyPower* by) {
    KrWords part[5];
    KrLongs d[5];
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 5; i++) part[i] = __builtin_convertvector(h[i], KrWords);
#pragma clang loop unroll(full)
    for (size_t to = 0; to < 5; to++) {
        d[to] = (KrLongs){0};
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 5; i++) kr_poly1305_add(&d[to], &part[i], i <= to ? &by->r[to - i] : &by->s[5u + to - i]);
    }
    /* What is more than 26 bits goes to the next part. Two of these chains run side by side. */
    const KrLongs most = (KrLongs){0} + 0x3ffffffu;
    static const uint8_t order[7][2] = {{3, 4}, {0, 1}, {4, 0}, {1, 2}, {0, 1}, {2, 3}, {3, 4}};
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 7; i++) {
        const KrLongs more = d[order[i][0]] >> 26;
        d[order[i][0]] &= most;
        d[order[i][1]] += order[i][1] == 0 ? more + (more << 2) : more;
    }
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 5; i++) h[i] = d[i];
}

/* Adds four blocks to the four numbers. They are in the order 0, 2, 1, 3, because that takes one shuffle less. */
KR_CRYPTO_PART void kr_poly1305_take(KrLongs h[5], const uint8_t* text) {
    KrLongs x, y;
    memcpy(&x, text, sizeof(x));
    memcpy(&y, text + sizeof(x), sizeof(y));
    const KrLongs low = KR_MIXED(x, y, 0, 4, 2, 6), high = KR_MIXED(x, y, 1, 5, 3, 7);
    const KrLongs most = (KrLongs){0} + 0x3ffffffu;
    h[0] += low & most;
    h[1] += low >> 26 & most;
    h[2] += (low >> 52 | high << 12) & most;
    h[3] += high >> 14 & most;
    h[4] += high >> 40 | ((KrLongs){0} + (1u << 24));
}

KR_CRYPTO_PART void kr_poly1305_power(KrPolyPower* power, const KrLongs h[5]) {
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 5; i++) {
        power->r[i] = __builtin_convertvector(h[i], KrWords);
        power->s[i] = power->r[i] * 5u;
    }
}

/* Adds `count` times 128 bytes, at least one, to the sum `h`. `r` has 124 bits, and `h` a few more than 130. */
KR_CRYPTO_PART void kr_poly1305_eights(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t count) {
    const uint64_t most = 0x3ffffffu;
    const uint64_t r_parts[5] = {r[0] & most, r[0] >> 26 & most, (r[0] >> 52 | r[1] << 12) & most, r[1] >> 14 & most, r[1] >> 40};
    const uint64_t h_parts[5] = {h[0] & most, h[0] >> 26 & most, (h[0] >> 52 | h[1] << 12) & most, h[1] >> 14 & most, h[1] >> 40 | h[2] << 24};
    KrLongs second[5], last[5], fourth[5], eighth[5], a[5], b[5];
    for (size_t i = 0; i < 5; i++) {
        second[i] = (KrLongs){0} + r_parts[i];
        a[i] = (KrLongs){h_parts[i], 0, 0, 0};
        b[i] = (KrLongs){0};
    }
    KrPolyPower power, by_eighth;
    kr_poly1305_power(&power, second);
    kr_poly1305_times(second, &power);
    /* r^2 times r^2, 1 and r are three of the powers for the end. The fourth is r. */
    for (size_t i = 0; i < 5; i++) last[i] = (KrLongs){second[i][0], i == 0, r_parts[i], 0};
    kr_poly1305_power(&power, second);
    kr_poly1305_times(last, &power);
    for (size_t i = 0; i < 5; i++) {
        eighth[i] = fourth[i] = (KrLongs){0} + last[i][0];
        last[i][3] = r_parts[i];
    }
    kr_poly1305_power(&power, fourth);
    kr_poly1305_times(eighth, &power);
    kr_poly1305_power(&by_eighth, eighth);

    kr_poly1305_take(a, text);
    kr_poly1305_take(b, text + 64);
    for (count--; count > 0; count--) {
        text += 128;
        kr_poly1305_times(a, &by_eighth);
        kr_poly1305_times(b, &by_eighth);
        kr_poly1305_take(a, text);
        kr_poly1305_take(b, text + 64);
    }
    kr_poly1305_times(a, &power);
    for (size_t i = 0; i < 5; i++) a[i] += b[i];
    kr_poly1305_power(&power, last);
    kr_poly1305_times(a, &power);

    uint64_t sum[5];
    for (size_t i = 0; i < 5; i++) sum[i] = a[i][0] + a[i][1] + a[i][2] + a[i][3];
    unsigned __int128 all = sum[0] + ((unsigned __int128)sum[1] << 26) + ((unsigned __int128)sum[2] << 52);
    const uint64_t low = (uint64_t)all;
    all = (all >> 64) + ((unsigned __int128)sum[3] << 14) + ((unsigned __int128)sum[4] << 40);
    const uint64_t over = (uint64_t)(all >> 66) * 5u;
    unsigned __int128 end = (unsigned __int128)low + over;
    h[0] = (uint64_t)end;
    end = (end >> 64) + (uint64_t)all;
    h[1] = (uint64_t)end;
    h[2] = (uint64_t)(end >> 64) + ((uint64_t)(all >> 64) & 3u);
}

#if defined(__aarch64__)
KR_UNUSED __attribute__((noinline)) static void kr_poly1305_plain(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t count) {
    kr_poly1305_eights(h, r, text, count);
}
#endif

#if defined(KR_CRYPTO_AVX2)
KR_CRYPTO_AVX2 void kr_poly1305_avx2(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t count) {
    kr_poly1305_eights(h, r, text, count);
}
#endif

/* Adds the text of `len` bytes from `from` to `to`, full eights of blocks. The library never asks for anything else. False
 * without AVX2, where this isn't faster than the library: then nothing has happened. */
KR_UNUSED static bool kr_poly1305_many(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t len, size_t from, size_t to) {
    if (KR_UNLIKELY(from >= to || to > len || (to - from) % 128u != 0)) __builtin_trap();
#if defined(KR_CRYPTO_AVX2)
    if (kr_crypto_has_avx2()) {
        kr_poly1305_avx2(h, r, text + from, (to - from) / 128u);
        return true;
    }
#endif
#if defined(__aarch64__)
    kr_poly1305_plain(h, r, text + from, (to - from) / 128u);
    return true;
#else
    (void)h, (void)r, (void)text;
    return false;
#endif
}

/* ---- argon2 ----
 *
 * A block has 1024 bytes: 8 rows of 16 numbers. A row is four vectors, `a` to `d`, and the four numbers at the same place
 * of these are mixed with each other. Two rows go side by side, so that the processor doesn't have to wait. */

KR_CRYPTO_PART void kr_argon2_add(KrLongs* a, const KrLongs* b) {
    const KrLongs low = (KrLongs){0} + 0xffffffffu;
    *a += *b + 2 * ((*a & low) * (*b & low));
}

KR_CRYPTO_PART void kr_argon2_turn(KrLongs* d, const KrLongs* a, int by) {
    *d ^= *a;
    *d = *d >> by | *d << (64 - by);
}

KR_CRYPTO_PART void kr_argon2_mix(KrLongs a[2], KrLongs b[2], KrLongs c[2], KrLongs d[2]) {
    static const uint8_t by[4] = {32, 24, 16, 63};
#pragma clang loop unroll(full)
    for (size_t step = 0; step < 4; step += 2) {
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 2; i++) kr_argon2_add(&a[i], &b[i]);
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 2; i++) kr_argon2_turn(&d[i], &a[i], by[step]);
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 2; i++) kr_argon2_add(&c[i], &d[i]);
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 2; i++) kr_argon2_turn(&b[i], &c[i], by[step + 1u]);
    }
}

/* Turns the four numbers of a row by one, two or three places. */
#define KR_TURNED(x, by) KR_MIXED(x, x, by, (by + 1) % 4, (by + 2) % 4, (by + 3) % 4)

/* The same for a column, which has two of the numbers in each of two vectors. Each vector has a second column beside it. */
KR_CRYPTO_PART void kr_argon2_turn_columns(KrLongs x[2], bool back) {
    const KrLongs one = KR_MIXED(x[0], x[1], 1, 4, 3, 6), other = KR_MIXED(x[0], x[1], 5, 0, 7, 2);
    x[back] = one;
    x[!back] = other;
}

/* Mixes the blocks `a` and `b` into the block `to`. With `adds`, `to` keeps what it had and gets the result on top, with `^`.
 * `to` can be `a` or `b`. */
KR_CRYPTO_PART void kr_argon2_block(uint64_t to[128], const uint64_t a[128], const uint64_t b[128], bool adds) {
    KrLongs before[32], z[32];
    for (size_t i = 0; i < 32; i++) {
        KrLongs x, y;
        memcpy(&x, a + i * 4u, sizeof(x));
        memcpy(&y, b + i * 4u, sizeof(y));
        before[i] = z[i] = x ^ y;
    }
    for (size_t i = 0; i < 32; i += 8) {
        KrLongs p[4][2];
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 8; k++) p[k % 4u][k / 4u] = z[i + k];
        kr_argon2_mix(p[0], p[1], p[2], p[3]);
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 2; k++) {
            p[1][k] = KR_TURNED(p[1][k], 1);
            p[2][k] = KR_TURNED(p[2][k], 2);
            p[3][k] = KR_TURNED(p[3][k], 3);
        }
        kr_argon2_mix(p[0], p[1], p[2], p[3]);
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 2; k++) {
            p[1][k] = KR_TURNED(p[1][k], 3);
            p[2][k] = KR_TURNED(p[2][k], 2);
            p[3][k] = KR_TURNED(p[3][k], 1);
        }
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 8; k++) z[i + k] = p[k % 4u][k / 4u];
    }
    for (size_t i = 0; i < 4; i++) {
        KrLongs p[4][2];
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 8; k++) p[k / 2u][k % 2u] = z[i + k * 4u];
        kr_argon2_mix(p[0], p[1], p[2], p[3]);
        kr_argon2_turn_columns(p[1], false);
        KrLongs c = p[2][0];
        p[2][0] = p[2][1];
        p[2][1] = c;
        kr_argon2_turn_columns(p[3], true);
        kr_argon2_mix(p[0], p[1], p[2], p[3]);
        kr_argon2_turn_columns(p[1], true);
        c = p[2][0];
        p[2][0] = p[2][1];
        p[2][1] = c;
        kr_argon2_turn_columns(p[3], false);
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 8; k++) z[i + k * 4u] = p[k / 2u][k % 2u];
    }
    for (size_t i = 0; i < 32; i++) {
        KrLongs x = {0};
        if (adds) memcpy(&x, to + i * 4u, sizeof(x));
        x ^= before[i] ^ z[i];
        memcpy(to + i * 4u, &x, sizeof(x));
    }
}

#if defined(__aarch64__) && !defined(__APPLE__)
/* ARM processors in servers are faster with one number after the other: they turn it and add twice a product in one
 * instruction each. On a Neoverse-V2, argon2 with 1 MB takes 735 microseconds with vectors and 352 like this. */
KR_CRYPTO_PART void kr_argon2_add_one(uint64_t* a, uint64_t b) {
    /* The sum doesn't wait for the product: that alone is 10 % of the time. */
    uint64_t product = (uint64_t)(uint32_t)*a * (uint32_t)b, sum = *a + b;
    KR_IN_ORDER(product);
    KR_IN_ORDER(sum);
    *a = sum + (product << 1);
}

KR_CRYPTO_PART void kr_argon2_one(uint64_t* a, uint64_t* b, uint64_t* c, uint64_t* d) {
    static const uint8_t by[4] = {32, 24, 16, 63};
#pragma clang loop unroll(full)
    for (size_t step = 0; step < 4; step += 2) {
        kr_argon2_add_one(a, *b);
        *d ^= *a;
        *d = *d >> by[step] | *d << (64 - by[step]);
        kr_argon2_add_one(c, *d);
        *b ^= *c;
        *b = *b >> by[step + 1u] | *b << (64 - by[step + 1u]);
    }
}

/* Eight pairs of numbers, `far` apart from each other: a row or two columns. */
KR_CRYPTO_PART void kr_argon2_sixteen(uint64_t* z, size_t far) {
    uint64_t v[16];
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) v[i] = z[i / 2u * far + i % 2u];
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 4; i++) kr_argon2_one(&v[i], &v[4 + i], &v[8 + i], &v[12 + i]);
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 4; i++) kr_argon2_one(&v[i], &v[4 + (i + 1) % 4], &v[8 + (i + 2) % 4], &v[12 + (i + 3) % 4]);
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) z[i / 2u * far + i % 2u] = v[i];
}

KR_UNUSED __attribute__((noinline)) static void kr_argon2_plain(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds) {
    uint64_t before[128], z[128];
    for (size_t i = 0; i < 128; i++) before[i] = z[i] = a[i] ^ b[i];
    for (size_t i = 0; i < 128; i += 16) kr_argon2_sixteen(z + i, 2);
    for (size_t i = 0; i < 16; i += 2) kr_argon2_sixteen(z + i, 16);
    if (adds) {
        for (size_t i = 0; i < 128; i++) to[i] ^= before[i] ^ z[i];
    } else {
        for (size_t i = 0; i < 128; i++) to[i] = before[i] ^ z[i];
    }
}
#else
KR_UNUSED __attribute__((noinline)) static void kr_argon2_plain(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds) {
    kr_argon2_block(to, a, b, adds);
}
#endif

#if defined(KR_CRYPTO_AVX2)
KR_CRYPTO_AVX2 void kr_argon2_avx2(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds) {
    kr_argon2_block(to, a, b, adds);
}
#endif

/* `to`, `a` and `b` are places in a list of `len` blocks. The library never asks for one that isn't there. */
KR_UNUSED static void kr_argon2_mix_blocks(uint64_t* blocks, size_t len, size_t to, size_t a, size_t b, bool adds) {
    if (KR_UNLIKELY(to >= len || a >= len || b >= len)) __builtin_trap();
#if defined(KR_CRYPTO_AVX2)
    if (kr_crypto_has_avx2()) {
        kr_argon2_avx2(blocks + to * 128u, blocks + a * 128u, blocks + b * 128u, adds);
        return;
    }
#endif
    kr_argon2_plain(blocks + to * 128u, blocks + a * 128u, blocks + b * 128u, adds);
}

/* ---- SHA-512 ----
 *
 * ARM processors of Apple and newer ones of others have instructions for it, and work out two of the 80 rounds at once with
 * them. On x86-64, the 80 numbers that the text gives are worked out for four blocks at once: 141 nanoseconds for a block
 * instead of 169 on an AMD, and 225 instead of 306 on an Intel. For all others, the code in `stdlib/crypto` is as fast as
 * it goes. */

typedef uint64_t KrPair __attribute__((vector_size(16)));
typedef uint8_t KrPairBytes __attribute__((vector_size(16)));

/* The second number of `a` and the first of `b`. */
#define KR_PAIR_BETWEEN(a, b) KR_MIXED(a, b, 1, 2)
/* The first byte of each number in the text is its highest one. */
#define KR_PAIR_TURNED(b) (KrPair) KR_MIXED(b, b, 7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8)

#if defined(__aarch64__) && !defined(KR_CRYPTO_PLAIN) && (defined(__APPLE__) || defined(__linux__))
#define KR_SHA512_FAST 1

KR_UNUSED static bool kr_sha512_look(void) {
#if defined(__APPLE__)
    return true;
#else
    return (getauxval(AT_HWCAP) & 1ul << 21) != 0; /* HWCAP_SHA512 */
#endif
}

KR_UNUSED __attribute__((noinline)) static size_t kr_sha512_blocks_fast(uint64_t state[8], const uint64_t numbers[80], const uint8_t* text, size_t count) {
    KrPair s[4];
    memcpy(s, state, sizeof(s));
    for (size_t block = 0; block < count; block++, text += 128) {
        KrPair ab = s[0], cd = s[1], ef = s[2], gh = s[3], w[8];
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 8; i++) {
            KrPairBytes b;
            memcpy(&b, text + i * 16u, sizeof(b));
            w[i] = KR_PAIR_TURNED(b);
        }
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 40; i++) {
            KrPair number;
            memcpy(&number, numbers + i * 2u, sizeof(number));
            KrPair sum = w[i % 8u] + number;
            sum = KR_MIXED(sum, sum, 1, 0) + gh;
            __asm__(".arch_extension sha3\n\tsha512h %q0, %q1, %2.2d" : "+w"(sum) : "w"(KR_PAIR_BETWEEN(ef, gh)), "w"(KR_PAIR_BETWEEN(cd, ef)));
            const KrPair next = cd + sum;
            __asm__(".arch_extension sha3\n\tsha512h2 %q0, %q1, %2.2d" : "+w"(sum) : "w"(cd), "w"(ab));
            gh = ef;
            ef = next;
            cd = ab;
            ab = sum;
            if (i >= 32) continue;
            /* The word that comes 16 later. */
            KrPair word = w[i % 8u];
            __asm__(".arch_extension sha3\n\tsha512su0 %0.2d, %1.2d" : "+w"(word) : "w"(w[(i + 1u) % 8u]));
            __asm__(".arch_extension sha3\n\tsha512su1 %0.2d, %1.2d, %2.2d"
                    : "+w"(word)
                    : "w"(w[(i + 7u) % 8u]), "w"(KR_PAIR_BETWEEN(w[(i + 4u) % 8u], w[(i + 5u) % 8u])));
            w[i % 8u] = word;
        }
        s[0] += ab;
        s[1] += cd;
        s[2] += ef;
        s[3] += gh;
    }
    memcpy(state, s, sizeof(s));
    return count;
}
#elif defined(KR_CRYPTO_AVX2)
#define KR_SHA512_FAST 1

KR_UNUSED static bool kr_sha512_look(void) { return kr_crypto_has_avx2(); }

/* For numbers and for vectors of them. */
#define KR_SHA512_TURN(x, by) ((x) >> (by) | (x) << (64 - (by)))

/* One round. The numbers don't move: the next round names them one place further. `both` is `b ^ c`. The compiler has to add
 * in this order, so that what is ready early doesn't wait for the rest. */
#define KR_SHA512_ROUND(a, b, c, d, e, f, g, h, sum)                                                             \
    do {                                                                                                         \
        h += (sum);                                                                                              \
        KR_IN_ORDER(h);                                                                                          \
        h += ~e & g;                                                                                             \
        KR_IN_ORDER(h);                                                                                          \
        h += e & f;                                                                                              \
        KR_IN_ORDER(h);                                                                                          \
        h += KR_SHA512_TURN(e, 14) ^ KR_SHA512_TURN(e, 18) ^ KR_SHA512_TURN(e, 41);                              \
        KR_IN_ORDER(h);                                                                                          \
        d += h;                                                                                                  \
        const uint64_t next = a ^ b;                                                                             \
        h += (both & next) ^ b;                                                                                  \
        KR_IN_ORDER(h);                                                                                          \
        h += KR_SHA512_TURN(a, 28) ^ KR_SHA512_TURN(a, 34) ^ KR_SHA512_TURN(a, 39);                              \
        both = next;                                                                                             \
    } while (0)

/* The numbers of the text that a new one is made of: 15 and 2 places before it. */
#define KR_SHA512_EARLY(x) (KR_SHA512_TURN(x, 1) ^ KR_SHA512_TURN(x, 8) ^ (x) >> 7)
#define KR_SHA512_LATE(x) (KR_SHA512_TURN(x, 19) ^ KR_SHA512_TURN(x, 61) ^ (x) >> 6)

/* The 80 rounds of one block. Its sums are `far` places apart. */
KR_CRYPTO_PART void kr_sha512_rounds(uint64_t state[8], const uint64_t* sums, size_t far) {
    uint64_t a = state[0], b = state[1], c = state[2], d = state[3], e = state[4], f = state[5], g = state[6], h = state[7];
    uint64_t both = b ^ c;
    for (size_t i = 0; i < 80; i += 8, sums += 8u * far) {
        KR_SHA512_ROUND(a, b, c, d, e, f, g, h, sums[0]);
        KR_SHA512_ROUND(h, a, b, c, d, e, f, g, sums[far]);
        KR_SHA512_ROUND(g, h, a, b, c, d, e, f, sums[2u * far]);
        KR_SHA512_ROUND(f, g, h, a, b, c, d, e, sums[3u * far]);
        KR_SHA512_ROUND(e, f, g, h, a, b, c, d, sums[4u * far]);
        KR_SHA512_ROUND(d, e, f, g, h, a, b, c, sums[5u * far]);
        KR_SHA512_ROUND(c, d, e, f, g, h, a, b, sums[6u * far]);
        KR_SHA512_ROUND(b, c, d, e, f, g, h, a, sums[7u * far]);
    }
    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
    state[4] += e;
    state[5] += f;
    state[6] += g;
    state[7] += h;
}

/* Four blocks, with the same number of each of them at once. */
KR_CRYPTO_AVX2 void kr_sha512_four(uint64_t state[8], const uint64_t numbers[80], const uint8_t* text) {
    KrLongs w[16], sums[80];
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i += 2) {
        KrPair of[4];
#pragma clang loop unroll(full)
        for (size_t block = 0; block < 4; block++) {
            KrPairBytes b;
            memcpy(&b, text + block * 128u + i * 8u, sizeof(b));
            of[block] = KR_PAIR_TURNED(b);
        }
        const KrLongs some = KR_MIXED(of[0], of[1], 0, 2, 1, 3), others = KR_MIXED(of[2], of[3], 0, 2, 1, 3);
        w[i] = KR_MIXED(some, others, 0, 1, 4, 5);
        w[i + 1u] = KR_MIXED(some, others, 2, 3, 6, 7);
    }
    for (size_t from = 0; from < 80; from += 16) {
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 16; i++) {
            if (from > 0) w[i] += w[(i + 9u) % 16u] + KR_SHA512_EARLY(w[(i + 1u) % 16u]) + KR_SHA512_LATE(w[(i + 14u) % 16u]);
            sums[from + i] = w[i] + numbers[from + i];
        }
    }
#pragma clang loop unroll(disable)
    for (size_t block = 0; block < 4; block++) kr_sha512_rounds(state, (const uint64_t*)sums + block, 4);
}

/* Fewer than four blocks stay for the library: for one alone, vectors take a fifth longer than its code on an AMD. */
KR_UNUSED static size_t kr_sha512_blocks_fast(uint64_t state[8], const uint64_t numbers[80], const uint8_t* text, size_t count) {
    const size_t fours = count / 4u;
    for (size_t i = 0; i < fours; i++) kr_sha512_four(state, numbers, text + i * 512u);
    return fours * 4u;
}
#endif

/* Works blocks of 128 bytes into the state, from `from` on, and gives how many of the `count` it has done: the library does the
 * others. It never asks for more than there are. */
KR_UNUSED static size_t kr_sha512_blocks(uint64_t state[8], const uint64_t numbers[80], const uint8_t* text, size_t len, size_t from, size_t count) {
    if (KR_UNLIKELY(from > len || count > (len - from) / 128u)) __builtin_trap();
#if defined(KR_SHA512_FAST)
    static atomic_int fast; /* 0 until somebody has looked, then 1 for no and 2 for yes */
    int known = atomic_load_explicit(&fast, memory_order_relaxed);
    if (known == 0) {
        known = kr_sha512_look() ? 2 : 1;
        atomic_store_explicit(&fast, known, memory_order_relaxed);
    }
    if (known == 2) return kr_sha512_blocks_fast(state, numbers, text + from, count);
#else
    (void)state, (void)numbers, (void)text;
#endif
    return 0;
}
#endif
