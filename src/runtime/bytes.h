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

/* ---- Bytes as text: hex and base64 ----
 *
 * Keys and tokens are written like this too. So no byte decides a jump or a place in memory, because then the time would tell
 * something about it. Only the length and whether the text is right can be seen from outside. The tables below are in
 * registers, where every place takes the same time.
 *
 * With 16 bytes at a time, the end of a text is a block like the others, so its last bytes are looked at twice or have
 * something harmless behind them. A loop for them would take longer than all else in a short text. */

#if defined(KR_UTF8_FAST)
#define KR_BYTES_CODE KR_UTF8_CODE static inline

KR_BYTES_CODE void kr_bytes_store(uint8_t* to, KrBytes16 v) { memcpy(to, &v, sizeof(v)); }

/* The first `n` bytes of `v`, at most 16. With a copy from an array, clang would make a call of `memcpy` out of this. */
KR_BYTES_CODE void kr_bytes_store_part(uint8_t* to, KrBytes16 v, size_t n) {
    kr_u128 all;
    memcpy(&all, &v, sizeof(all));
    uint64_t low = (uint64_t)all;
    if (n >= 8) {
        uint64_t last = (uint64_t)(all >> (8 * (n - 8)));
        memcpy(to, &low, 8);
        memcpy(to + n - 8, &last, 8);
    } else if (n >= 4) {
        uint32_t first = (uint32_t)low;
        uint32_t last = (uint32_t)(low >> (8 * (n - 4)));
        memcpy(to, &first, 4);
        memcpy(to + n - 4, &last, 4);
    } else if (n > 0) {
        to[0] = (uint8_t)low;
        to[n / 2] = (uint8_t)(low >> (8 * (n / 2)));
        to[n - 1] = (uint8_t)(low >> (8 * (n - 1)));
    }
}

/* The first 8 and the last 8 of 8 to 16 bytes. */
KR_BYTES_CODE KrBytes16 kr_bytes_ends(const uint8_t* p, size_t len) {
    typedef uint64_t Words __attribute__((vector_size(16)));
    return (KrBytes16)(Words){kr_utf8_word(p), kr_utf8_word(p + len - 8)};
}

/* The bytes from `i` on, at most 16, and `fill` in the places behind them. */
KR_BYTES_CODE KrBytes16 kr_bytes_rest(const uint8_t* p, size_t i, size_t len, uint8_t fill) {
    typedef uint64_t Words __attribute__((vector_size(16)));
    const KrBytes16 places = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    size_t n = len - i;
    const KrBytes16 behind = (KrBytes16)(places >= (uint8_t)n) & fill;
    if (len >= 16) return kr_utf8_rest(p, i, len) | behind;
    uint64_t low = 0;
    uint64_t high = 0;
    p += i;
    if (n >= 8) {
        low = kr_utf8_word(p);
        high = kr_utf8_word(p + n - 8) >> 1 >> (8 * (16 - n) - 1); /* in two steps, because a shift by 64 isn't allowed */
    } else if (n >= 4) {
        uint32_t first;
        uint32_t last;
        memcpy(&first, p, 4);
        memcpy(&last, p + n - 4, 4);
        low = first | (uint64_t)last << 8 * (n - 4);
    } else if (n > 0) {
        low = p[0] | (uint64_t)p[n / 2] << 8 * (n / 2) | (uint64_t)p[n - 1] << 8 * (n - 1);
    }
    return (KrBytes16)(Words){low, high} | behind;
}

/* The letters of an alphabet, in tables for the two halves of a byte. The upper half says which kind of letter a byte can be,
 * and the lower half says which kinds don't have it. So a byte is a letter if the two have no bit in common. The third table
 * has what makes a value out of a letter, for each upper half. */
typedef struct KrLetters {
    KrBytes16 not_in;
    KrBytes16 kind;
    KrBytes16 move;
} KrLetters;

/* What each letter stands for. `*wrong` gets a bit if one of them isn't in the alphabet. `other` is 8 for a letter that has its
 * move 8 places behind the usual one, and otherwise 0. */
KR_BYTES_CODE KrBytes16 kr_letters_values(KrBytes16 v, KrLetters set, KrBytes16 other, KrBytes16* wrong) {
    KrBytes16 upper = v >> 4;
    *wrong |= kr_utf8_pick(set.not_in, v & 15) & kr_utf8_pick(set.kind, upper);
    return v + kr_utf8_pick(set.move, upper | other);
}
#endif

/* The way for a processor that can't do that, one byte after the other. */

/* All bits if `c` is from `first` to `last`, or none. All three are below 256. */
KR_UNUSED static inline uint32_t kr_bytes_within(uint32_t c, uint32_t first, uint32_t last) {
    uint32_t all = 0u - (((first - 1u - c) & (c - last - 1u)) >> 31);
    __asm__("" : "+r"(all)); /* or clang sees what this is and makes a jump out of it */
    return all;
}

/* ---- Hex ---- */

#if defined(KR_UTF8_FAST)
/* The digits of 16 bytes, in two halves. */
KR_BYTES_CODE void kr_hex_digits(KrBytes16 v, KrBytes16 digits[2]) {
    const KrBytes16 set = {'0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f'};
    KrBytes16 first = kr_utf8_pick(set, v >> 4);
    KrBytes16 second = kr_utf8_pick(set, v & 15);
    digits[0] = __builtin_shufflevector(first, second, 0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23);
    digits[1] = __builtin_shufflevector(first, second, 8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31);
}

KR_UTF8_CODE static void kr_hex_encode_fast(const uint8_t* in, size_t len, uint8_t* to) {
    KrBytes16 digits[2];
    if (len < 8) {
        kr_hex_digits(kr_bytes_rest(in, 0, len, 0), digits);
        kr_bytes_store_part(to, digits[0], len * 2);
    } else if (len < 16) {
        kr_hex_digits(kr_bytes_ends(in, len), digits);
        kr_bytes_store(to, digits[0]);
        kr_bytes_store(to + len * 2 - 16, digits[1]);
    } else {
        for (size_t i = 0; i < len; i += 16) {
            if (i > len - 16) i = len - 16;
            kr_hex_digits(kr_utf8_load(in + i), digits);
            kr_bytes_store(to + i * 2, digits[0]);
            kr_bytes_store(to + i * 2 + 16, digits[1]);
        }
    }
}

/* 32 digits as 16 bytes. */
KR_BYTES_CODE KrBytes16 kr_hex_bytes(KrBytes16 a, KrBytes16 b, KrBytes16* wrong) {
    const KrLetters set = {
        .not_in = {6, 4, 4, 4, 4, 4, 4, 6, 6, 6, 7, 7, 7, 7, 7, 7},
        .kind = {4, 4, 4, 1, 2, 4, 2, 4, 4, 4, 4, 4, 4, 4, 4, 4},
        .move = {0, 0, 0, 208, 201, 0, 169}, /* 0 - '0', 10 - 'A', 10 - 'a' */
    };
    const KrBytes16 none = {0};
#if defined(__x86_64__)
    typedef short Shorts __attribute__((vector_size(16)));
    /* Multiplies the first one of two values by 16, and adds the second one. */
    const Shorts times_16 = {16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8, 16 | 1 << 8};
    a = (KrBytes16)__builtin_ia32_pmaddubsw128((KrChars16)kr_letters_values(a, set, none, wrong), (KrChars16)times_16);
    b = (KrBytes16)__builtin_ia32_pmaddubsw128((KrChars16)kr_letters_values(b, set, none, wrong), (KrChars16)times_16);
    return (KrBytes16)__builtin_ia32_packuswb128((Shorts)a, (Shorts)b);
#else
    KrBytes16 first = __builtin_shufflevector(a, b, 0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30);
    KrBytes16 second = __builtin_shufflevector(a, b, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19, 21, 23, 25, 27, 29, 31);
    return kr_letters_values(first, set, none, wrong) << 4 | kr_letters_values(second, set, none, wrong);
#endif
}

/* `len` is the number of bytes, and there are twice as many digits. */
KR_UTF8_CODE static bool kr_hex_decode_fast(const uint8_t* in, size_t len, uint8_t* to) {
    KrBytes16 wrong = {0};
    if (len < 8) {
        KrBytes16 a = kr_bytes_rest(in, 0, len * 2, '0');
        kr_bytes_store_part(to, kr_hex_bytes(a, a, &wrong), len);
    } else if (len < 16) {
        KrBytes16 made = kr_hex_bytes(kr_utf8_load(in), kr_utf8_load(in + len * 2 - 16), &wrong);
        kr_bytes_store_part(to, made, 8);
        kr_bytes_store_part(to + len - 8, (KrBytes16)((kr_u128)made >> 64), 8);
    } else {
        for (size_t i = 0; i < len; i += 16) {
            if (i > len - 16) i = len - 16;
            kr_bytes_store(to + i, kr_hex_bytes(kr_utf8_load(in + i * 2), kr_utf8_load(in + i * 2 + 16), &wrong));
        }
    }
    return kr_utf8_none(wrong);
}
#endif

KR_UNUSED static void kr_hex_encode_plain(const uint8_t* in, size_t len, uint8_t* to) {
    for (size_t i = 0; i < len * 2u; i++) {
        uint32_t half = i % 2u == 0 ? in[i / 2u] >> 4 : in[i / 2u] & 15u;
        to[i] = (uint8_t)(half + '0' + (kr_bytes_within(half, 10, 15) & ('a' - '0' - 10)));
    }
}

KR_UNUSED static KrStr kr_hex_encode(KrStrView data) {
    if (data.len > SIZE_MAX / 2u) kr_fatal("out of memory");
    KrStr out = kr_bytes_new(data.len * 2u);
    if (data.len == 0) return out;
#if defined(KR_UTF8_FAST)
    if (kr_utf8_can()) {
        kr_hex_encode_fast(data.ptr, data.len, out.ptr);
        return out;
    }
#endif
    kr_hex_encode_plain(data.ptr, data.len, out.ptr);
    return out;
}

/* 0 to 15, or above 255 for a byte that is not a hex digit. */
KR_UNUSED static inline uint32_t kr_hex_value(uint32_t c) {
    uint32_t value = kr_bytes_within(c, '0', '9') & (c - '0' + 1u);
    c |= 32u;
    return (value | (kr_bytes_within(c, 'a', 'f') & (c - 'a' + 11u))) - 1u;
}

KR_UNUSED static bool kr_hex_decode_plain(const uint8_t* in, size_t len, uint8_t* to) {
    uint32_t all = 0;
    for (size_t i = 0; i < len; i++) {
        uint32_t value = kr_hex_value(in[i * 2u]) << 4 | kr_hex_value(in[i * 2u + 1u]);
        all |= value;
        to[i] = (uint8_t)value;
    }
    return all < 256u;
}

/* Reads small and capital letters. False, with an empty `out`, if the text is not
 * hex or has an odd length. */
KR_UNUSED static bool kr_hex_decode(KrStrView text, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    if (text.len % 2u != 0) return false;
    if (text.len == 0) return true;
    KrStr bytes = kr_bytes_new(text.len / 2u);
#if defined(KR_UTF8_FAST)
    bool right = kr_utf8_can() ? kr_hex_decode_fast(text.ptr, bytes.len, bytes.ptr) : kr_hex_decode_plain(text.ptr, bytes.len, bytes.ptr);
#else
    bool right = kr_hex_decode_plain(text.ptr, bytes.len, bytes.ptr);
#endif
    if (!right) {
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

#if defined(KR_UTF8_FAST)
/* The first 12 bytes as 16 letters. */
KR_BYTES_CODE KrBytes16 kr_base64_letters(KrBytes16 v, KrBytes16 moves) {
    typedef uint16_t Pairs __attribute__((vector_size(16)));
    /* Three bytes make four letters: aaaaaabb bbbbcccc ccdddddd. The second one is there twice now, so that each letter has
     * all its bits in one pair of bytes. */
    v = __builtin_shufflevector(v, v, 1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10);
    Pairs first = (Pairs)v & (Pairs){0xFC00, 0x0FC0, 0xFC00, 0x0FC0, 0xFC00, 0x0FC0, 0xFC00, 0x0FC0};
    Pairs second = (Pairs)v & (Pairs){0x03F0, 0x003F, 0x03F0, 0x003F, 0x03F0, 0x003F, 0x03F0, 0x003F};
#if defined(__x86_64__)
    /* SSE can't move each pair by another number of bits, but it can multiply. */
    typedef short Shorts __attribute__((vector_size(16)));
    Pairs by = {16, 256, 16, 256, 16, 256, 16, 256};
    __asm__("" : "+x"(by)); /* or clang makes several slower steps out of it */
    first = (Pairs)__builtin_ia32_pmulhuw128((Shorts)first, (Shorts){64, 1024, 64, 1024, 64, 1024, 64, 1024});
    second *= by;
#else
    first >>= (Pairs){10, 6, 10, 6, 10, 6, 10, 6};
    second <<= (Pairs){4, 8, 4, 8, 4, 8, 4, 8};
#endif
    KrBytes16 six = (KrBytes16)(first | second);
    /* 0 for small letters, 1 to 12 for digits and signs, 13 for capital letters */
    KrBytes16 kind = ((KrBytes16)(six > 51) & (six - 51)) | ((KrBytes16)(six < 26) & 13);
    return six + kr_utf8_pick(moves, kind);
}

KR_UTF8_CODE static void kr_base64_encode_fast(const uint8_t* in, size_t len, uint8_t* to, bool url) {
    /* 'a' - 26, ten times '0' - 52, the two signs, and 'A' */
    const KrBytes16 normal_moves = {71, 252, 252, 252, 252, 252, 252, 252, 252, 252, 252, 237, 240, 65};
    const KrBytes16 url_moves = {71, 252, 252, 252, 252, 252, 252, 252, 252, 252, 252, 239, 32, 65};
    const KrBytes16 moves = url ? url_moves : normal_moves;
    size_t i = 0;
    /* This looks at 16 bytes and takes 12 of them. */
    for (; len - i >= 16; i += 12, to += 16) kr_bytes_store(to, kr_base64_letters(kr_utf8_load(in + i), moves));
    if (len - i > 12) {
        kr_bytes_store(to, kr_base64_letters(kr_bytes_rest(in, i, len, 0), moves));
        i += 12;
        to += 16;
    }
    kr_bytes_store_part(to, kr_base64_letters(kr_bytes_rest(in, i, len, 0), moves), (len - i + 2) / 3 * 4);
}

/* 16 letters as 12 bytes, with 4 zeros behind them. */
KR_BYTES_CODE KrBytes16 kr_base64_bytes(KrBytes16 v, KrLetters set, uint8_t other, KrBytes16* wrong) {
    v = kr_letters_values(v, set, (KrBytes16)(v == other) & 8, wrong);
    typedef uint32_t Fours __attribute__((vector_size(16)));
#if defined(__x86_64__)
    typedef short Shorts __attribute__((vector_size(16)));
    /* Adds two values, with the first one times 64, and then two pairs, with the first one times 4096. */
    const Shorts times_64 = {64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8, 64 | 1 << 8};
    Shorts pairs = (Shorts)__builtin_ia32_pmaddubsw128((KrChars16)v, (KrChars16)times_64);
    Fours fours = (Fours)__builtin_ia32_pmaddwd128(pairs, (Shorts){4096, 1, 4096, 1, 4096, 1, 4096, 1});
#else
    typedef uint16_t Pairs __attribute__((vector_size(16)));
    Pairs pairs = (Pairs)v;
    pairs = (pairs & 255) << 6 | pairs >> 8;
    Fours fours = (Fours)pairs;
    fours = (fours & 65535) << 12 | fours >> 16;
#endif
    return kr_utf8_pick((KrBytes16)fours, (KrBytes16){2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, 255, 255, 255, 255});
}

/* `len` letters without the = signs, never one more than a multiple of 4. */
KR_UTF8_CODE static bool kr_base64_decode_fast(const uint8_t* in, size_t len, uint8_t* to, bool url) {
    /* The move for / and _ is 8 places behind the one for the other letters with the same upper half. */
    const KrLetters normal_set = {
        .not_in = {21, 17, 17, 17, 17, 17, 17, 17, 17, 17, 19, 26, 27, 27, 27, 26},
        .kind = {16, 16, 1, 2, 4, 8, 4, 8, 16, 16, 16, 16, 16, 16, 16, 16},
        .move = {0, 0, 19, 4, 191, 191, 185, 185, 0, 0, 16},
    };
    const KrLetters url_set = {
        .not_in = {37, 33, 33, 33, 33, 33, 33, 33, 33, 33, 35, 59, 59, 58, 59, 51},
        .kind = {32, 32, 1, 2, 4, 8, 4, 16, 32, 32, 32, 32, 32, 32, 32, 32},
        .move = {0, 0, 17, 4, 191, 191, 185, 185, 0, 0, 0, 0, 0, 224},
    };
    const KrLetters set = url ? url_set : normal_set;
    const uint8_t other = url ? '_' : '/';
    KrBytes16 wrong = {0};
    size_t i = 0;
    /* This writes 16 bytes, and 12 of them count. With 22 letters there is room for that. */
    for (; len - i >= 22; i += 16, to += 12) {
        kr_bytes_store(to, kr_base64_bytes(kr_utf8_load(in + i), set, other, &wrong));
    }
    if (len - i >= 16) {
        kr_bytes_store_part(to, kr_base64_bytes(kr_utf8_load(in + i), set, other, &wrong), 12);
        i += 16;
        to += 12;
    }
    /* At most 15 letters are left. An A stands for 0, so all bits after the last byte have to be 0. */
    KrBytes16 last = kr_base64_bytes(kr_bytes_rest(in, i, len, 'A'), set, other, &wrong);
    size_t n = (len - i) * 3 / 4;
    kr_bytes_store_part(to, last, n);
    const KrBytes16 places = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    return kr_utf8_none(wrong | (last & (KrBytes16)(places >= (uint8_t)n)));
}
#endif

/* 0 to 63 as a letter. */
KR_UNUSED static inline uint8_t kr_base64_letter(uint32_t six, bool url) {
    uint32_t c = six + 'A';
    c += kr_bytes_within(six, 26, 63) & ('a' - 26 - 'A');
    c -= kr_bytes_within(six, 52, 63) & ('a' - 26 - '0' + 52);
    c -= kr_bytes_within(six, 62, 63) & (url ? '0' - 52 - '-' + 62 : '0' - 52 - '+' + 62);
    c += kr_bytes_within(six, 63, 63) & (url ? '_' - '-' - 1 : '/' - '+' - 1);
    return (uint8_t)c;
}

KR_UNUSED static void kr_base64_encode_plain(const uint8_t* in, size_t len, uint8_t* to, bool url) {
    for (size_t i = 0; i < len; i += 3) {
        uint32_t bits = 0;
        for (size_t j = i; j < i + 3u; j++) bits = bits << 8 | (j < len ? in[j] : 0u);
        for (unsigned move = 24u; move > 0; to++) {
            move -= 6u;
            *to = kr_base64_letter(bits >> move & 63u, url);
        }
    }
}

KR_UNUSED static KrStr kr_base64_encode(KrStrView data, bool url) {
    size_t groups = data.len / 3u + (data.len % 3u != 0);
    if (groups > SIZE_MAX / 4u) kr_fatal("out of memory");
    KrStr out = kr_bytes_new(groups * 4u);
    if (groups == 0) return out;
#if defined(KR_UTF8_FAST)
    if (kr_utf8_can()) {
        kr_base64_encode_fast(data.ptr, data.len, out.ptr, url);
    } else
#endif
    {
        kr_base64_encode_plain(data.ptr, data.len, out.ptr, url);
    }
    size_t missing = groups * 3u - data.len;
    if (url) {
        out.len -= missing;
    } else {
        if (missing > 0) out.ptr[out.len - 1u] = '=';
        if (missing > 1) out.ptr[out.len - 2u] = '=';
    }
    return out;
}

/* 0 to 63, or above 255 for a byte that is not allowed. */
KR_UNUSED static inline uint32_t kr_base64_value(uint32_t c, bool url) {
    uint32_t value = kr_bytes_within(c, 'A', 'Z') & (c - 'A' + 1u);
    value |= kr_bytes_within(c, 'a', 'z') & (c - 'a' + 27u);
    value |= kr_bytes_within(c, '0', '9') & (c - '0' + 53u);
    uint32_t sign = url ? '-' : '+';
    uint32_t last = url ? '_' : '/';
    return (value | (kr_bytes_within(c, sign, sign) & 63u) | (kr_bytes_within(c, last, last) & 64u)) - 1u;
}

KR_UNUSED static bool kr_base64_decode_plain(const uint8_t* in, size_t len, uint8_t* to, bool url) {
    uint32_t all = 0;
    uint32_t bits = 0;
    unsigned have = 0; /* so many bits are there that are in no byte yet */
    for (size_t i = 0; i < len; i++) {
        uint32_t value = kr_base64_value(in[i], url);
        all |= value;
        bits = bits << 6 | (value & 63u);
        have += 6u;
        if (have >= 8u) {
            have -= 8u;
            *to++ = (uint8_t)(bits >> have);
            bits &= (1u << have) - 1u;
        }
    }
    return (all < 256u) & (bits == 0);
}

/* Reads exactly what `kr_base64_encode` writes, so every value has one spelling.
 * Missing or extra = signs, spaces, line breaks and left-over bits are errors.
 * False, with an empty `out`, on an error. */
KR_UNUSED static bool kr_base64_decode(KrStrView text, bool url, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    size_t len = text.len;
    if (len == 0) return true;
    if (!url) {
        if (len % 4u != 0) return false;
        if (text.ptr[len - 1u] == '=') len--;
        if (text.ptr[len - 1u] == '=') len--;
    }
    size_t rest = len % 4u;
    if (rest == 1) return false;
    KrStr bytes = kr_bytes_new(len / 4u * 3u + (rest == 0 ? 0u : rest - 1u));
#if defined(KR_UTF8_FAST)
    bool right = kr_utf8_can() ? kr_base64_decode_fast(text.ptr, len, bytes.ptr, url) : kr_base64_decode_plain(text.ptr, len, bytes.ptr, url);
#else
    bool right = kr_base64_decode_plain(text.ptr, len, bytes.ptr, url);
#endif
    if (!right) {
        kr_str_drop(&bytes);
        return false;
    }
    *out = bytes;
    return true;
}

/* ---- SHA-256 (FIPS 180-4) ----
 *
 * A hash that goes on has three parts, and whoever works it out keeps them: the state, the number
 * of bytes until now, and in `rest` the bytes after the last full block of 64.
 *
 *     memcpy(state, kr_sha256_first, 32);          and `len` is 0
 *     kr_sha256_add(state, &len, rest, part);      any number of times
 *     kr_sha256_finish(state, len, rest, hash);    writes 32 bytes. More parts can still follow */

KR_UNUSED static const uint32_t kr_sha256_first[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                                                      0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};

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

/* Not inline, so that the fast way needs no room for the numbers of this one. */
KR_UNUSED __attribute__((noinline)) static void kr_sha256_blocks_plain(uint32_t state[8], const uint8_t* p, size_t count) {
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
typedef uint8_t KrFourBytes __attribute__((vector_size(16)));

#if defined(__aarch64__)
#define KR_SHA256_CODE KR_UNUSED static inline

KR_UNUSED static bool kr_sha256_look(void) {
#if defined(__APPLE__)
    return true;
#else
    return (getauxval(AT_HWCAP) & 1ul << 6) != 0; /* HWCAP_SHA2 */
#endif
}

/* Four of the 64 rounds. All of it is one piece, so that clang makes the copy for the second
 * instruction and not for the first. The next rounds wait for the first one, so that is 10 % faster
 * on an M1 Pro. The & keeps `w` out of the registers that are written before its last use. */
KR_SHA256_CODE void kr_sha256_rounds(KrFour s[2], KrFour w) {
    KrFour abcd;
    __asm__(".arch_extension sha2\n\tmov %2.16b, %0.16b\n\tsha256h %q0, %q1, %3.4s\n\tsha256h2 %q1, %q2, %3.4s"
            : "+&w"(s[0]), "+w"(s[1]), "=&w"(abcd)
            : "w"(w));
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

/* Works one block, as sixteen words, into the state. */
KR_SHA256_CODE __attribute__((always_inline)) void kr_sha256_block(KrFour s[2], KrFour w[4], const uint32_t* all) {
    const KrFour before[2] = {s[0], s[1]};
#pragma clang loop unroll(full)
    for (size_t i = 0; i < 16; i++) {
        KrFour numbers;
        memcpy(&numbers, all + i * 4u, sizeof(numbers));
        kr_sha256_rounds(s, w[i % 4u] + numbers);
        if (i < 12) w[i % 4u] = kr_sha256_next(w[i % 4u], w[(i + 1u) % 4u], w[(i + 2u) % 4u], w[(i + 3u) % 4u]);
    }
    s[0] += before[0];
    s[1] += before[1];
}

KR_SHA256_CODE void kr_sha256_blocks_fast(uint32_t state[8], const uint8_t* p, size_t count) {
    KrFour s[2];
    kr_sha256_load(s, state);
    /* Clang would load each of the constants from a place of its own. Now it takes them all from the list. */
    const uint32_t* all = kr_sha256_numbers;
    __asm__("" : "+r"(all));
    for (; count > 0; count--, p += 64) {
        KrFour w[4];
#pragma clang loop unroll(full)
        for (size_t i = 0; i < 4; i++) {
            /* The first byte of each word is its highest one. */
            KrFourBytes b;
            memcpy(&b, p + i * 16u, sizeof(b));
            w[i] = (KrFour)__builtin_shufflevector(b, b, 3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12);
        }
        kr_sha256_block(s, w, all);
    }
    kr_sha256_store(state, s);
}

/* The rounds of PBKDF2: `u` is the hash of the round before, and `sum` all of them until now. A text and its hash are always
 * 96 bytes together, 768 bits. Everything stays in registers from one hash to the next, which takes a fifth less time. */
KR_SHA256_CODE __attribute__((noinline)) void kr_pbkdf2_fast(const uint32_t inner[8], const uint32_t outer[8], uint32_t u[8], uint32_t sum[8], uint64_t count) {
    const uint32_t* all = kr_sha256_numbers;
    __asm__("" : "+r"(all));
    KrFour from[2][2], words[2], total[2];
    kr_sha256_load(from[0], inner);
    kr_sha256_load(from[1], outer);
    memcpy(words, u, sizeof(words));
    memcpy(total, sum, sizeof(total));
    for (; count > 0; count--) {
#pragma clang loop unroll(full)
        for (size_t k = 0; k < 2; k++) {
            KrFour s[2] = {from[k][0], from[k][1]}, w[4] = {words[0], words[1], {0x80000000u, 0, 0, 0}, {0, 0, 0, 768}};
            kr_sha256_block(s, w, all);
            uint32_t out[8];
            kr_sha256_store(out, s);
            memcpy(words, out, sizeof(words));
        }
        total[0] ^= words[0];
        total[1] ^= words[1];
    }
    memcpy(u, words, sizeof(words));
    memcpy(sum, total, sizeof(total));
}
#endif

#if defined(KR_SHA256_FAST)
KR_UNUSED static bool kr_sha256_is_fast(void) {
    static atomic_int fast; /* 0 until somebody has looked, then 1 for no and 2 for yes */
    int known = atomic_load_explicit(&fast, memory_order_relaxed);
    if (known == 0) {
        known = kr_sha256_look() ? 2 : 1;
        atomic_store_explicit(&fast, known, memory_order_relaxed);
    }
    return known == 2;
}
#endif

/* Works `count` blocks of 64 bytes into the state. */
KR_UNUSED static void kr_sha256_blocks(uint32_t state[8], const uint8_t* p, size_t count) {
#if defined(KR_SHA256_FAST)
    if (kr_sha256_is_fast()) {
        kr_sha256_blocks_fast(state, p, count);
        return;
    }
#endif
    kr_sha256_blocks_plain(state, p, count);
}

KR_UNUSED static void kr_sha256_add(uint32_t state[8], uint64_t* len, uint8_t rest[64], KrStrView data) {
    const uint8_t* p = data.ptr;
    size_t left = data.len;
    size_t used = (size_t)(*len % 64u);
    *len += left;
    if (used > 0) {
        size_t take = left < 64u - used ? left : 64u - used;
        if (take > 0) memcpy(rest + used, p, take);
        if (used + take < 64u) return;
        kr_sha256_blocks(state, rest, 1);
        p += take;
        left -= take;
    }
    if (left >= 64u) {
        kr_sha256_blocks(state, p, left / 64u);
        p += left / 64u * 64u;
        left %= 64u;
    }
    if (left > 0) memcpy(rest, p, left);
}

/* The last part of a text of `len` bytes: `used` bytes, at most 119. The others are in the state. */
KR_UNUSED static void kr_sha256_end(const uint32_t state[8], uint64_t len, const uint8_t* rest, size_t used, uint8_t out[32]) {
    /* After the bytes come a 1 bit, zeros up to the end of a block, and the number of bits. */
    uint8_t last[128] = {0};
    size_t size = used < 56u ? 64u : 128u;
    if (used > 0) memcpy(last, rest, used);
    last[used] = 0x80u;
    uint64_t bits = __builtin_bswap64(len * 8u);
    memcpy(last + size - sizeof(bits), &bits, sizeof(bits));

    uint32_t s[8];
    memcpy(s, state, sizeof(s));
    kr_sha256_blocks(s, last, size / 64u);
    for (size_t i = 0; i < 8; i++) s[i] = __builtin_bswap32(s[i]);
    memcpy(out, s, sizeof(s));
}

KR_UNUSED static void kr_sha256_finish(const uint32_t state[8], uint64_t len, const uint8_t rest[64], uint8_t out[32]) {
    kr_sha256_end(state, len, rest, (size_t)(len % 64u), out);
}

KR_UNUSED static void kr_sha256(KrStrView data, uint8_t out[32]) {
    if (data.len < 120u) {
        kr_sha256_end(kr_sha256_first, data.len, data.ptr, data.len, out);
        return;
    }
    uint32_t state[8];
    memcpy(state, kr_sha256_first, sizeof(state));
    kr_sha256_blocks(state, data.ptr, data.len / 64u);
    kr_sha256_end(state, data.len, data.ptr + data.len / 64u * 64u, data.len % 64u, out);
}

/* HMAC (RFC 2104): the hash of the key and the data, and then the hash of the key and that hash. */
KR_UNUSED static void kr_hmac_sha256(KrStrView key, KrStrView data, uint8_t out[32]) {
    uint8_t text[120] = {0};
    if (key.len > 64u) kr_sha256(key, text);
    else if (key.len > 0) memcpy(text, key.ptr, key.len);
    for (size_t i = 0; i < 64; i++) text[i] ^= 0x36u;
    uint8_t* inner = text + 64;
    if (data.len < 56u) {
        if (data.len > 0) memcpy(inner, data.ptr, data.len);
        kr_sha256((KrStrView){text, 64u + data.len}, inner);
    } else {
        uint32_t state[8];
        memcpy(state, kr_sha256_first, sizeof(state));
        kr_sha256_blocks(state, text, 1);
        size_t full = data.len / 64u;
        if (full > 0) kr_sha256_blocks(state, data.ptr, full);
        kr_sha256_end(state, 64u + (uint64_t)data.len, data.ptr + full * 64u, data.len % 64u, inner);
    }
    for (size_t i = 0; i < 64; i++) text[i] ^= 0x36u ^ 0x5cu;
    kr_sha256((KrStrView){text, 96}, out);
}

/* The same as `kr_pbkdf2_fast`, for every processor. */
KR_UNUSED static void kr_pbkdf2_plain(const uint32_t inner[8], const uint32_t outer[8], uint32_t u[8], uint32_t sum[8], uint64_t count) {
    uint8_t block[64] = {[32] = 0x80, [62] = 3}; /* 768 bits */
    for (; count > 0; count--) {
        for (size_t k = 0; k < 2; k++) {
            for (size_t i = 0; i < 8; i++) u[i] = __builtin_bswap32(u[i]);
            memcpy(block, u, 32);
            memcpy(u, k == 0 ? inner : outer, 32);
            kr_sha256_blocks_plain(u, block, 1);
        }
        for (size_t i = 0; i < 8; i++) sum[i] ^= u[i];
    }
}

/* `count` more rounds of PBKDF2 (RFC 8018). `inner` and `outer` are the states after the key, `last` is the hash of the round
 * before, and `sum` all of them until now. */
KR_UNUSED static void kr_pbkdf2_sha256(const uint32_t inner[8], const uint32_t outer[8], uint8_t last[32], uint8_t sum[32], uint32_t count) {
    uint32_t u[8], all[8];
    memcpy(u, last, sizeof(u));
    memcpy(all, sum, sizeof(all));
    for (size_t i = 0; i < 8; i++) u[i] = __builtin_bswap32(u[i]), all[i] = __builtin_bswap32(all[i]);
#if defined(KR_SHA256_FAST)
    if (kr_sha256_is_fast()) kr_pbkdf2_fast(inner, outer, u, all, count);
    else kr_pbkdf2_plain(inner, outer, u, all, count);
#else
    kr_pbkdf2_plain(inner, outer, u, all, count);
#endif
    for (size_t i = 0; i < 8; i++) u[i] = __builtin_bswap32(u[i]), all[i] = __builtin_bswap32(all[i]);
    memcpy(last, u, sizeof(u));
    memcpy(sum, all, sizeof(all));
}

#endif
