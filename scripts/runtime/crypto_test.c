/* Checks src/runtime/crypto.h: each way to work out many numbers at once gives the same as a simple version, which is
 * written as the RFCs say it.
 *
 *   crypto_test          all of it
 *
 * What the results of whole messages are is tested in `stdlib/test_crypto.kr`. */
#include "kraken_rt.h"
#include "crypto.h"

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            _exit(1);                                                                    \
        }                                                                                \
    } while (0)

static uint64_t next_number(void) {
    static uint64_t x = 88172645463325252u;
    x ^= x << 13;
    x ^= x >> 7;
    return x ^= x << 17;
}

/* ---- RFC 8439, Section 2.3 ---- */

static uint32_t left(uint32_t x, int by) { return x << by | x >> (32 - by); }

static void quarter(uint32_t v[16], int a, int b, int c, int d) {
    v[a] += v[b], v[d] = left(v[d] ^ v[a], 16);
    v[c] += v[d], v[b] = left(v[b] ^ v[c], 12);
    v[a] += v[b], v[d] = left(v[d] ^ v[a], 8);
    v[c] += v[d], v[b] = left(v[b] ^ v[c], 7);
}

static void simple_chacha20(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t blocks) {
    for (size_t n = 0; n < blocks; n++) {
        uint32_t first[16], v[16];
        memcpy(first, start, sizeof(first));
        first[12] = counter + (uint32_t)n;
        memcpy(v, first, sizeof(v));
        for (int i = 0; i < 10; i++) {
            for (int k = 0; k < 4; k++) quarter(v, k, 4 + k, 8 + k, 12 + k);
            for (int k = 0; k < 4; k++) quarter(v, k, 4 + (k + 1) % 4, 8 + (k + 2) % 4, 12 + (k + 3) % 4);
        }
        for (int i = 0; i < 64; i++) text[n * 64 + (size_t)i] ^= (uint8_t)((v[i / 4] + first[i / 4]) >> (i % 4 * 8));
    }
}

/* ---- RFC 8439, Section 2.5: numbers of 17 bytes, one byte after the other ---- */

static void add_bytes(uint32_t h[17], const uint32_t c[17]) {
    uint32_t sum = 0;
    for (int i = 0; i < 17; i++) sum += h[i] + c[i], h[i] = sum & 255u, sum >>= 8;
}

/* What is 2^130 or more comes back in at the bottom, five times. */
static void fold(uint32_t h[17]) {
    uint32_t sum = (h[16] >> 2) * 5u;
    h[16] &= 3u;
    for (int i = 0; i < 17; i++) sum += h[i], h[i] = sum & 255u, sum >>= 8;
}

static void times(uint32_t h[17], const uint32_t r[17]) {
    uint32_t out[17], sum = 0;
    for (int i = 0; i < 17; i++) {
        out[i] = 0;
        /* 2^136 is the same as 320. */
        for (int k = 0; k < 17; k++) out[i] += h[k] * (k <= i ? r[i - k] : 320u * r[i + 17 - k]);
    }
    for (int i = 0; i < 17; i++) sum += out[i], h[i] = sum & 255u, sum >>= 8;
    for (int again = 0; again < 2; again++) {
        sum *= 320u;
        for (int i = 0; i < 17; i++) sum += h[i], h[i] = sum & 255u, sum >>= 8;
        fold(h);
    }
}

/* The same number always looks the same after this. */
static void smallest(uint32_t h[17]) {
    static const uint32_t five[17] = {5};
    for (int again = 0; again < 3; again++) fold(h);
    uint32_t more[17];
    memcpy(more, h, sizeof(more));
    add_bytes(more, five);
    if (more[16] >> 2 != 0) {
        more[16] &= 3u;
        memcpy(h, more, sizeof(more));
    }
}

static void to_bytes(uint32_t out[17], const uint64_t* numbers, size_t count) {
    memset(out, 0, 17 * sizeof(out[0]));
    for (size_t i = 0; i < 17; i++) out[i] = i / 8u < count ? (uint32_t)(numbers[i / 8u] >> i % 8u * 8u) & 255u : 0;
}

static void simple_poly1305(uint32_t h[17], const uint64_t r[2], const uint8_t* text, size_t blocks) {
    uint32_t by[17], block[17];
    to_bytes(by, r, 2);
    for (size_t n = 0; n < blocks; n++) {
        for (size_t i = 0; i < 16; i++) block[i] = text[n * 16u + i];
        block[16] = 1;
        add_bytes(h, block);
        times(h, by);
    }
}

/* ---- RFC 9106, Sections 3.5 and 3.6 ---- */

static uint64_t right(uint64_t x, int by) { return x >> by | x << (64 - by); }
static uint64_t sum(uint64_t x, uint64_t y) { return x + y + 2 * ((x & 0xffffffffu) * (y & 0xffffffffu)); }

static void mix(uint64_t* v[16], int a, int b, int c, int d) {
    *v[a] = sum(*v[a], *v[b]), *v[d] = right(*v[d] ^ *v[a], 32);
    *v[c] = sum(*v[c], *v[d]), *v[b] = right(*v[b] ^ *v[c], 24);
    *v[a] = sum(*v[a], *v[b]), *v[d] = right(*v[d] ^ *v[a], 16);
    *v[c] = sum(*v[c], *v[d]), *v[b] = right(*v[b] ^ *v[c], 63);
}

static void permute(uint64_t* v[16]) {
    for (int k = 0; k < 4; k++) mix(v, k, 4 + k, 8 + k, 12 + k);
    for (int k = 0; k < 4; k++) mix(v, k, 4 + (k + 1) % 4, 8 + (k + 2) % 4, 12 + (k + 3) % 4);
}

static void simple_argon2(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds) {
    uint64_t r[128], z[128];
    for (int i = 0; i < 128; i++) r[i] = z[i] = a[i] ^ b[i];
    uint64_t* v[16];
    for (int row = 0; row < 8; row++) {
        for (int i = 0; i < 16; i++) v[i] = &z[row * 16 + i];
        permute(v);
    }
    for (int column = 0; column < 8; column++) {
        for (int i = 0; i < 16; i++) v[i] = &z[i / 2 * 16 + column * 2 + i % 2];
        permute(v);
    }
    for (int i = 0; i < 128; i++) to[i] = (adds ? to[i] : 0) ^ r[i] ^ z[i];
}

/* ---- FIPS 180-4, Section 6.4 ---- */

static void simple_sha512(uint64_t state[8], const uint64_t numbers[80], const uint8_t* text, size_t count) {
    for (; count > 0; count--, text += 128) {
        uint64_t w[80], v[8];
        for (int i = 0; i < 80; i++) {
            if (i >= 16) {
                const uint64_t a = w[i - 15], b = w[i - 2];
                w[i] = w[i - 16] + w[i - 7] + (right(a, 1) ^ right(a, 8) ^ a >> 7) + (right(b, 19) ^ right(b, 61) ^ b >> 6);
                continue;
            }
            w[i] = 0;
            for (int k = 0; k < 8; k++) w[i] = w[i] << 8 | text[i * 8 + k];
        }
        memcpy(v, state, sizeof(v));
        for (int i = 0; i < 80; i++) {
            const uint64_t a = v[0], b = v[1], c = v[2], e = v[4];
            const uint64_t one = v[7] + (right(e, 14) ^ right(e, 18) ^ right(e, 41)) + ((e & v[5]) ^ (~e & v[6])) + numbers[i] + w[i];
            const uint64_t two = (right(a, 28) ^ right(a, 34) ^ right(a, 39)) + ((a & b) ^ (a & c) ^ (b & c));
            memmove(v + 1, v, 7 * sizeof(v[0]));
            v[4] += one;
            v[0] = one + two;
        }
        for (int i = 0; i < 8; i++) state[i] += v[i];
    }
}

/* The numbers for the rounds are any here. The right ones are in the library. */
static void check_sha512(void) {
    static uint8_t text[9 * 128 + 16];
    for (size_t i = 0; i < 3000; i++) {
        uint64_t numbers[80], want[8], got[8];
        for (size_t k = 0; k < sizeof(text); k++) text[k] = (uint8_t)next_number();
        for (size_t k = 0; k < 80; k++) numbers[k] = next_number();
        for (size_t k = 0; k < 8; k++) want[k] = got[k] = next_number();
        const size_t count = i % 10u, from = i % 17u, done = kr_sha512_blocks(got, numbers, text, sizeof(text), from, count);
        CHECK(done <= count, "SHA-512, more blocks than there are");
        simple_sha512(want, numbers, text + from, done);
        CHECK(memcmp(want, got, sizeof(got)) == 0, "SHA-512");
        if (i == 9) printf("SHA-512, blocks of 9 with vectors: %zu\n", done);
    }
}

/* ---- Every way against the simple one ---- */

typedef void Chacha20(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count);
typedef void Poly1305(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t count);
typedef void Argon2(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds);

static void check_poly1305(const char* name, Poly1305* poly1305) {
    static uint8_t text[7 * 128 + 16];
    for (size_t i = 0; i < 4000; i++) {
        /* The largest and smallest numbers are the ones where something could go over. */
        const uint64_t all = i % 4u == 0 ? ~(uint64_t)0 : 0, none = i % 7u == 0 ? 0 : ~(uint64_t)0;
        for (size_t k = 0; k < sizeof(text); k++) text[k] = (uint8_t)((next_number() | (i % 5u == 0 ? all : 0)) & (i % 9u == 0 ? none : ~(uint64_t)0));
        const uint64_t r[2] = {((next_number() | all) & none) & 0x0ffffffc0fffffffu, ((next_number() | all) & none) & 0x0ffffffc0ffffffcu};
        uint64_t h[3] = {(next_number() | all) & none, (next_number() | all) & none, next_number() % 5u};
        uint32_t want[17], got[17];
        to_bytes(want, h, 3);
        const size_t count = i % 7u + 1u, from = i % 16u;
        simple_poly1305(want, r, text + from, count * 8u);
        poly1305(h, r, text + from, count);
        CHECK(h[2] <= 4, "the sum stays small");
        to_bytes(got, h, 3);
        smallest(want);
        smallest(got);
        CHECK(memcmp(want, got, sizeof(want)) == 0, name);
    }
}

/* With r = 1, the result is the sum of all blocks, so each number and each carry at the end can be reached exactly. */
static void check_carries(const char* name, Poly1305* poly1305) {
    static const uint8_t last[] = {0, 1, 5, 0xf0, 0xf6, 0xfb, 0xff};
    for (size_t i = 0; i < 7u * 7u * 16u; i++) {
        static uint8_t text[2 * 128];
        const size_t count = i % 2u + 1u, at = i / 49u % (count * 8u) * 16u;
        memset(text, 0, sizeof(text));
        memset(text + at, 0xff, 16);
        text[at] = last[i % 7u], text[at + 8] = last[i / 7u % 7u];
        const uint64_t r[2] = {1, 0};
        uint64_t h[3] = {0, 0, 0};
        uint32_t want[17] = {0}, got[17];
        simple_poly1305(want, r, text, count * 8u);
        poly1305(h, r, text, count);
        to_bytes(got, h, 3);
        smallest(want), smallest(got);
        CHECK(memcmp(want, got, sizeof(want)) == 0, name);
    }
}

static void check(const char* name, Chacha20* chacha20, Poly1305* poly1305, Argon2* argon2) {
    if (poly1305 != NULL) check_poly1305(name, poly1305), check_carries(name, poly1305);
    enum { MOST = 5 * 512, ROOM = 64 };
    for (size_t i = 0; i < 3000; i++) {
        uint32_t start[16];
        for (size_t k = 0; k < 16; k++) start[k] = (uint32_t)next_number();
        uint8_t want[ROOM + MOST + ROOM], got[sizeof(want)];
        for (size_t k = 0; k < sizeof(want); k++) want[k] = got[k] = (uint8_t)next_number();
        /* Every third time, the number of the block starts again at 0 somewhere in the text. */
        const uint32_t counter = i % 3u == 0 ? 0u - (uint32_t)(i % 41u) : (uint32_t)next_number();
        const size_t count = i % 6u, from = 3 + i % (ROOM - 3);
        simple_chacha20(start, counter, want + from, count * 8u);
        chacha20(start, counter, got + from, count);
        CHECK(memcmp(want, got, sizeof(want)) == 0, name);
    }
    static uint64_t want[4][128], got[4][128];
    for (size_t i = 0; i < 3000; i++) {
        for (size_t k = 0; k < 4u * 128u; k++) {
            /* Often the largest and smallest halves, for what goes over. */
            const uint64_t n = next_number(), high = n % 5u == 0 ? 0xffffffff00000000u : n % 7u == 0 ? 0xffffffffu : 0;
            want[k / 128u][k % 128u] = got[k / 128u][k % 128u] = n | high;
        }
        const size_t to = i % 4u, a = i / 4u % 4u, b = i / 16u % 4u;
        simple_argon2(want[to], want[a], want[b], i / 64u % 2u == 1);
        argon2(got[to], got[a], got[b], i / 64u % 2u == 1);
        CHECK(memcmp(want, got, sizeof(want)) == 0, name);
    }
    printf("%s: right\n", name);
}

/* What the library calls, with a place in a longer text and in a list of blocks. */
static void from_the_library(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count) {
    kr_chacha20_xor(start, counter, text - 3, count * 512u + 3u, 3, count * 512u + 3u);
}

/* Every length, and nothing around it changes. */
static void check_lengths(void) {
    for (size_t len = 0; len < 1700; len++) {
        uint32_t start[16];
        for (size_t k = 0; k < 16; k++) start[k] = (uint32_t)next_number();
        uint8_t want[1700 + 128], got[sizeof(want)];
        for (size_t k = 0; k < sizeof(want); k++) want[k] = got[k] = (uint8_t)next_number();
        const uint32_t counter = len % 2u == 0 ? 0u - (uint32_t)(len % 30u) : (uint32_t)next_number();
        uint8_t blocks[27 * 64] = {0};
        simple_chacha20(start, counter, blocks, 27);
        for (size_t k = 0; k < len; k++) want[64 + k] ^= blocks[k];
        kr_chacha20_xor(start, counter, got, sizeof(got), 64, 64 + len);
        CHECK(memcmp(want, got, sizeof(want)) == 0, "a text of any length");
        uint64_t key[64 + 1];
        for (size_t k = 0; k < 65; k++) key[k] = next_number();
        const uint64_t after = key[64];
        memset(blocks, 0, sizeof(blocks));
        simple_chacha20(start, 0, blocks, 8);
        kr_chacha20_first(start, key, len);
        CHECK(memcmp(blocks, key, len < 448 ? 64 + len : 512) == 0 && key[64] == after, "the first blocks");
    }
}

static void adds_from_the_library(uint64_t h[3], const uint64_t r[2], const uint8_t* text, size_t count) {
    if (kr_poly1305_many(h, r, text, count * 128u, 0, count * 128u)) return;
    /* The library adds them itself. */
    uint32_t sum[17];
    to_bytes(sum, h, 3);
    simple_poly1305(sum, r, text, count * 8u);
    memset(h, 0, 3 * sizeof(h[0]));
    for (size_t i = 0; i < 17; i++) h[i / 8u] |= (uint64_t)sum[i] << i % 8u * 8u;
}

static void in_a_list(uint64_t* to, const uint64_t* a, const uint64_t* b, bool adds) {
    static uint64_t list[3][128];
    memcpy(list[0], to, sizeof(list[0]));
    memcpy(list[1], a, sizeof(list[1]));
    memcpy(list[2], b, sizeof(list[2]));
    kr_argon2_mix_blocks(list[0], 3, 0, 1, 2, adds);
    memcpy(to, list[0], sizeof(list[0]));
}

#if defined(__x86_64__)
static void fours(const uint32_t start[16], uint32_t counter, uint8_t* text, size_t count) { kr_chacha20_fours(start, counter, text, count * 2u); }
#endif

int main(void) {
#if defined(__x86_64__)
    check("plain", fours, NULL, kr_argon2_plain);
#else
    check("plain", kr_chacha20_plain, kr_poly1305_plain, kr_argon2_plain);
#endif
#if defined(KR_CRYPTO_AVX2)
    if (kr_crypto_has_avx2()) check("AVX2", kr_chacha20_avx2, kr_poly1305_avx2, kr_argon2_avx2);
    else printf("AVX2: this processor doesn't have it\n");
#endif
    check("library", from_the_library, adds_from_the_library, in_a_list);
    check_lengths();
    check_sha512();
    return 0;
}
