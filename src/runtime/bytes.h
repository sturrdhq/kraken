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

KR_UNUSED static void kr_sha256_blocks(uint32_t state[8], const uint8_t* p, size_t count) {
    static const uint32_t k[64] = {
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
                          ((s[4] & s[5]) ^ (~s[4] & s[6])) + k[i] + w[i];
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
