/* ============================================================================
 * std/str: searching, changing and reading text
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs that use the module get it.
 *
 * - Results that own memory are a `KrStr` and are freed with `kr_str_drop`.
 * - A position is a byte offset. Searching valid UTF-8 for valid UTF-8 can only
 *   match between two characters, so such an offset is always safe to cut at.
 * - Looking for empty text finds it at once: `find` gives the place where it
 *   started looking, and `contains`, `starts_with` and `ends_with` are true. But
 *   `replace` and `split` leave the text as it is. Some languages split between
 *   all letters then.
 * - Nothing here depends on the system's language settings (its locale).
 * - Every function takes time in proportion to its input, whatever the input is.
 * ============================================================================ */
#ifndef KR_STD_TEXT
#define KR_STD_TEXT

#define KR_NOT_FOUND SIZE_MAX

/* ---- Searching ----
 *
 * This is the Two-Way algorithm (Crochemore and Perrin, 1991). It needs no extra
 * memory, and no text can make it slow. The simple way of searching takes
 * minutes for a long run of the same letter, which a visitor could send. */

/* Cuts the needle where its largest ending starts, by normal or reversed byte
 * order. `period` is how far that ending can move before it matches itself. */
KR_UNUSED static size_t kr_text_cut(KrStrView needle, bool reversed, size_t* period) {
    const uint8_t* x = needle.ptr;
    size_t cut = 0;
    size_t j = 0;
    size_t k = 1;
    size_t p = 1;
    while (j + k < needle.len) {
        uint8_t a = x[j + k];
        uint8_t b = x[cut + k - 1u];
        if (a == b) {
            if (k == p) {
                j += p;
                k = 1;
            } else {
                k++;
            }
        } else if (reversed ? a > b : a < b) {
            j += k;
            k = 1;
            p = j + 1u - cut;
        } else {
            j++;
            cut = j;
            k = 1;
            p = 1;
        }
    }
    *period = p;
    return cut;
}

/* ---- Finding text ----
 *
 * The search looks at 8 or 16 places at once. It never reads a byte before or after the text. */

typedef uint8_t KrSixteen __attribute__((vector_size(16)));

KR_UNUSED static inline KrSixteen kr_text_16(const uint8_t* at) {
    KrSixteen bytes;
    memcpy(&bytes, at, 16);
    return bytes;
}

KR_UNUSED static inline uint64_t kr_text_8(const uint8_t* at) {
    uint64_t bytes;
    memcpy(&bytes, at, 8);
    return bytes;
}

/* One bit for each byte of a comparison that is true. Shifted by `KR_TEXT_SHIFT`, the number of the bit is the number of the
 * byte. */
#if defined(__x86_64__)
#define KR_TEXT_SHIFT 0u
typedef char KrSixteenChars __attribute__((vector_size(16)));
KR_UNUSED static inline uint64_t kr_text_marks(KrSixteen equal) {
    return (uint64_t)(unsigned)__builtin_ia32_pmovmskb128((KrSixteenChars)equal);
}

/* The same for 64 bytes, and the number of the bit is always the number of the byte. */
KR_UNUSED static inline uint64_t kr_text_marks_64(const KrSixteen equal[4]) {
    uint64_t marks = 0;
    for (size_t k = 0; k < 4; k++) marks |= kr_text_marks(equal[k]) << (16u * k);
    return marks;
}
#else
#define KR_TEXT_SHIFT 2u
typedef uint16_t KrEightPairs __attribute__((vector_size(16)));
typedef uint8_t KrEightBytes __attribute__((vector_size(8)));
KR_UNUSED static inline uint64_t kr_text_marks(KrSixteen equal) {
    return (uint64_t)__builtin_convertvector((KrEightPairs)equal >> 4, KrEightBytes) & 0x8888888888888888u;
}

/* Adds up each pair of neighbours. */
KR_UNUSED static inline KrSixteen kr_text_pairs(KrSixteen a, KrSixteen b) {
    return __builtin_shufflevector(a, b, 0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30) +
           __builtin_shufflevector(a, b, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19, 21, 23, 25, 27, 29, 31);
}

/* The same for 64 bytes, and the number of the bit is always the number of the byte. Each byte keeps one bit, and three
 * times adding up neighbours puts eight of them into one byte. */
KR_UNUSED static inline uint64_t kr_text_marks_64(const KrSixteen equal[4]) {
    const KrSixteen bit = {1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128};
    KrSixteen all = kr_text_pairs(kr_text_pairs(equal[0] & bit, equal[1] & bit), kr_text_pairs(equal[2] & bit, equal[3] & bit));
    all = kr_text_pairs(all, all);
    uint64_t marks;
    memcpy(&marks, &all, 8);
    return marks;
}
#endif

/* A bit for each of eight bytes that is `byte`, and `>> 3` gives the number of the byte. Bytes behind the first one can have a
 * bit too much. */
KR_UNUSED static inline uint64_t kr_text_near(uint64_t bytes, uint8_t byte) {
    bytes ^= 0x0101010101010101u * byte;
    return (bytes - 0x0101010101010101u) & ~bytes & 0x8080808080808080u;
}

/* Where `byte` first is in the `len` bytes at `y`. */
KR_UNUSED static inline size_t kr_text_find_byte(const uint8_t* y, size_t len, uint8_t byte) {
    size_t j = 0;
    if (len < 8u) {
        while (j < len && y[j] != byte) j++;
        return j < len ? j : KR_NOT_FOUND;
    }
    /* Often it is near, as in a text with short parts, and 8 places are faster to look at than 16. */
    for (; j < 16u && j + 8u <= len; j += 8u) {
        uint64_t near = kr_text_near(kr_text_8(y + j), byte);
        if (near != 0) return j + ((size_t)__builtin_ctzll(near) >> 3);
    }
    if (len < 16u) {
        uint64_t near = kr_text_near(kr_text_8(y + len - 8u), byte);
        return near == 0 ? KR_NOT_FOUND : len - 8u + ((size_t)__builtin_ctzll(near) >> 3);
    }
    if (len > 80u) { /* if much is left, `memchr` is faster than the steps below, in spite of the call */
        const uint8_t* at = (const uint8_t*)memchr(y + j, byte, len - j);
        return at == NULL ? KR_NOT_FOUND : (size_t)(at - y);
    }
    for (; j < len; j += 16u) {
        if (j > len - 16u) j = len - 16u;
        uint64_t marks = kr_text_marks((KrSixteen)(kr_text_16(y + j) == (KrSixteen){0} + byte));
        if (marks != 0) return j + ((size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT);
    }
    return KR_NOT_FOUND;
}

/* A bit for each of eight bytes that JSON can't have in a text as it is: `"`, `\` and everything below 32. As in
 * `kr_text_near`, only the first bit counts. */
KR_UNUSED static inline uint64_t kr_text_near_special(uint64_t bytes) {
    uint64_t control = (bytes - 0x2020202020202020u) & ~bytes & 0x8080808080808080u;
    return kr_text_near(bytes, '"') | kr_text_near(bytes, '\\') | control;
}

/* The same for sixteen bytes, as in `kr_text_marks`. */
KR_UNUSED static inline uint64_t kr_text_special_marks(KrSixteen bytes) {
    return kr_text_marks((KrSixteen)(bytes == (KrSixteen){0} + '"') | (KrSixteen)(bytes == (KrSixteen){0} + '\\') |
                         (KrSixteen)(bytes < (KrSixteen){0} + 32u));
}

/* Where the first such byte is, from `start` on, or the end of the text. */
KR_UNUSED static size_t kr_text_plain_end(KrStrView s, size_t start) {
    if (start >= s.len) return s.len;
    const uint8_t* y = s.ptr + start;
    size_t len = s.len - start;
    if (len < 8u) {
        size_t j = 0;
        while (j < len && y[j] >= 32u && y[j] != '"' && y[j] != '\\') j++;
        return start + j;
    }
    uint64_t near = kr_text_near_special(kr_text_8(y));
    if (near != 0) return start + ((size_t)__builtin_ctzll(near) >> 3);
    if (len < 16u) {
        near = kr_text_near_special(kr_text_8(y + len - 8u));
        return near == 0 ? s.len : s.len - 8u + ((size_t)__builtin_ctzll(near) >> 3);
    }
    for (size_t j = 8; j < len; j += 16u) {
        if (j > len - 16u) j = len - 16u;
        uint64_t marks = kr_text_special_marks(kr_text_16(y + j));
        if (marks != 0) return start + j + ((size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT);
    }
    return s.len;
}

/* ---- The next of a few bytes ----
 *
 * `table` has 16 bytes and says which ones: each of them stands at the place of its lower half, so `table[b & 15] == b`. They are
 * all ASCII, and no two have the same lower half. Place 0 has 0 if the zero byte is one of them, and else 255. So one lookup
 * compares 16 bytes with all of them at once. */

#if defined(KR_UTF8_FAST)
/* 255 for each byte that is one of them. */
KR_UTF8_CODE static inline KrBytes16 kr_text_one_of(KrBytes16 bytes, KrBytes16 table) {
#if defined(__x86_64__)
    return (KrBytes16)(kr_utf8_pick(table, bytes) == bytes); /* the instruction itself takes only the lower half */
#else
    return (KrBytes16)(kr_utf8_pick(table, bytes & 15) == bytes);
#endif
}

/* The number of the first byte that is marked, or 16. */
KR_UTF8_CODE static inline size_t kr_text_first(KrBytes16 marked) {
    uint64_t marks = kr_text_marks((KrSixteen)marked);
    return marks == 0 ? 16u : (size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT;
}

/* At least 8 bytes from `start` on. */
KR_UTF8_CODE KR_NOINLINE static size_t kr_text_next_of_many(const uint8_t* y, size_t start, size_t len, const uint8_t* from) {
    KrBytes16 table = kr_utf8_load(from);
    size_t i = start;
    if (len - i < 16u) { /* the first and the last 8 */
        typedef uint64_t Both __attribute__((vector_size(16)));
        size_t k = kr_text_first(kr_text_one_of((KrBytes16)(Both){kr_text_8(y + i), kr_text_8(y + len - 8u)}, table));
        return k < 8u ? i + k : len - 16u + k;
    }
    for (bool is_far = false; len - i >= 16u;) {
        size_t k = kr_text_first(kr_text_one_of(kr_utf8_load(y + i), table));
        if (k < 16u) return i + k;
        i += 16u;
        if (is_far || i - start < 64u) continue;
        /* None is near, so it looks at 64 bytes in one round. */
        for (; len - i >= 64u; i += 64u) {
            KrBytes16 marked = {0};
            for (size_t k = 0; k < 64u; k += 16u) marked |= kr_text_one_of(kr_utf8_load(y + i + k), table);
            if (!kr_utf8_none(marked)) break;
        }
        is_far = true;
    }
    return i == len ? len : len - 16u + kr_text_first(kr_text_one_of(kr_utf8_load(y + len - 16u), table));
}
#endif

KR_UNUSED static inline size_t kr_text_next_of_simple(KrStrView s, size_t start, const uint8_t* from) {
    while (start < s.len && from[s.ptr[start] & 15u] != s.ptr[start]) start++;
    return start;
}

/* Where the first of these bytes is, from `start` on, or the end of the text. */
KR_UNUSED static inline size_t kr_text_next_of(KrStrView s, size_t start, const void* table) {
    const uint8_t* from = (const uint8_t*)table;
#if defined(KR_UTF8_FAST)
    if (s.len >= start + 8u && kr_utf8_can()) return kr_text_next_of_many(s.ptr, start, s.len, from);
#endif
    return kr_text_next_of_simple(s, start, from);
}

/* `kr_text_find` for a needle of at least two bytes that fits into the `len` bytes at `y`. It takes at most a few steps for
 * each byte, whatever is in the text. */
KR_UNUSED KR_NOINLINE static size_t kr_text_find_steady(const uint8_t* y, size_t len, KrStrView needle) {
    const uint8_t* x = needle.ptr;
    size_t m = needle.len;
    size_t last = len - m; /* the last place where it could start */
    size_t j = 0;
    size_t period;
    size_t other_period;
    size_t cut = kr_text_cut(needle, false, &period);
    size_t other_cut = kr_text_cut(needle, true, &other_period);
    if (other_cut > cut) {
        cut = other_cut;
        period = other_period;
    }
    bool repeats = memcmp(x, x + period, cut) == 0;
    if (!repeats) period = (cut > m - cut ? cut : m - cut) + 1u;

    size_t known = 0; /* this many bytes at the start already match */
    while (j <= last) {
        size_t i = cut > known ? cut : known;
        while (i < m && x[i] == y[j + i]) i++;
        if (i < m) {
            j += i - cut + 1u;
            known = 0;
            continue;
        }
        i = cut;
        while (i > known && x[i - 1u] == y[j + i - 1u]) i--;
        if (i <= known) return j;
        j += period;
        known = repeats ? m - period : 0;
    }
    return KR_NOT_FOUND;
}

/* The same, and fast for nearly every text: it looks for two bytes of the needle at 8 or 16 places at once, and compares the
 * rest where both are right. If too many places look right and are not, the search above goes on. */
KR_UNUSED KR_NOINLINE static size_t kr_text_find_long(const uint8_t* y, size_t len, KrStrView needle) {
    const uint8_t* x = needle.ptr;
    size_t m = needle.len;
    size_t last = len - m; /* the last place where it could start */
    size_t other = m - 1u; /* the last byte that is not like the first one, or simply the last one */
    while (other > 0 && x[other] == x[0]) other--;
    if (other == 0) other = m - 1u;
    size_t places = len - other; /* so many bytes have the second one behind them. This can be more than `last + 1`. */
    size_t steps = 0;
    size_t check = 80; /* here `memchr` may jump ahead */
    size_t wait = 64;
    size_t j = 0;
    while (j <= last) {
        if (j >= check) {
            /* It is faster if one of the two bytes is rare. If not, this comes less often each time. */
            size_t before = j;
            for (size_t k = 0;; k = other) {
                const uint8_t* at = (const uint8_t*)memchr(y + j + k, x[k], last - j + 1u);
                if (at == NULL) return KR_NOT_FOUND;
                j = (size_t)(at - y) - k;
                if (k != 0) break;
            }
            wait = j - before < 128u ? 2u * wait : 16u;
            check = j + wait;
        }
        uint64_t marks;
        unsigned shift;
        size_t width;
        if (j >= 16u) {
            width = 16u;
            if (j > places - 16u) j = places - 16u;
            marks = kr_text_marks((KrSixteen)((kr_text_16(y + j) == (KrSixteen){0} + x[0]) &
                                              (kr_text_16(y + j + other) == (KrSixteen){0} + x[other])));
            shift = KR_TEXT_SHIFT;
        } else if (places >= 8u) {
            width = 8u;
            if (j > places - 8u) j = places - 8u;
            marks = kr_text_near(kr_text_8(y + j), x[0]) & kr_text_near(kr_text_8(y + j + other), x[other]);
            shift = 3u;
        } else {
            width = 1u;
            marks = y[j] == x[0];
            shift = 0;
        }
        for (; marks != 0; marks &= marks - 1u) {
            size_t at = j + ((size_t)__builtin_ctzll(marks) >> shift);
            if (at > last) return KR_NOT_FOUND;
            size_t i = 0;
            while (i < m && x[i] == y[at + i]) i++;
            if (i == m) return at;
            steps += i;
        }
        j += width;
        if (steps > 4u * j + 256u && j <= last) {
            size_t at = kr_text_find_steady(y + j, len - j, needle);
            return at == KR_NOT_FOUND ? at : j + at;
        }
    }
    return KR_NOT_FOUND;
}

/* `kr_text_find` where it is called. */
KR_UNUSED static inline size_t kr_text_find_here(KrStrView s, KrStrView needle, size_t from) {
    if (from > s.len || needle.len > s.len - from) return KR_NOT_FOUND;
    if (needle.len == 0) return from;
    const uint8_t* y = s.ptr + from;
    size_t len = s.len - from;
    size_t at = needle.len == 1 ? kr_text_find_byte(y, len, needle.ptr[0]) : kr_text_find_long(y, len, needle);
    return at == KR_NOT_FOUND ? at : from + at;
}

/* Where `needle` first starts in `s`, at offset `from` or later. An empty needle
 * is found at `from`. */
KR_UNUSED KR_NOINLINE static size_t kr_text_find(KrStrView s, KrStrView needle, size_t from) { return kr_text_find_here(s, needle, from); }

KR_UNUSED static inline bool kr_text_contains(KrStrView s, KrStrView needle) {
    return kr_text_find(s, needle, 0) != KR_NOT_FOUND;
}

KR_UNUSED static inline bool kr_text_starts(KrStrView s, KrStrView start) {
    if (start.len == 0) return true;
    return start.len <= s.len && memcmp(s.ptr, start.ptr, start.len) == 0;
}

KR_UNUSED static inline bool kr_text_ends(KrStrView s, KrStrView end) {
    if (end.len == 0) return true;
    return end.len <= s.len && memcmp(s.ptr + (s.len - end.len), end.ptr, end.len) == 0;
}

KR_UNUSED KR_INLINE bool kr_text_starts_with(KrStrView s, KrStrView start) {
    if (KR_FIXED(start.len)) return start.len <= s.len && kr_same_fixed(s.ptr, start.ptr, start.len);
    return kr_text_starts(s, start);
}

KR_UNUSED KR_INLINE bool kr_text_ends_with(KrStrView s, KrStrView end) {
    if (KR_FIXED(end.len)) return end.len <= s.len && kr_same_fixed(s.ptr + (s.len - end.len), end.ptr, end.len);
    return kr_text_ends(s, end);
}

/* Goes through the parts between separators:
 *
 *     KrSplit parts = kr_text_split(s, separator);
 *     KrStrView part;
 *     while (kr_split_next(&parts, &part)) ...
 *
 * There is always one part more than there are separators, so empty text gives one
 * empty part. An empty separator splits nothing. The parts point into `s`. */
typedef struct KrSplit {
    KrStrView text;
    KrStrView separator;
    size_t at;
    bool done;
} KrSplit;

KR_UNUSED static inline KrSplit kr_text_split(KrStrView s, KrStrView separator) {
    return (KrSplit){.text = s, .separator = separator, .at = 0, .done = false};
}

KR_UNUSED static bool kr_split_next(KrSplit* it, KrStrView* part) {
    if (it->done) return false;
    size_t end = KR_NOT_FOUND;
    if (it->separator.len > 0) end = kr_text_find_here(it->text, it->separator, it->at);
    if (end == KR_NOT_FOUND) {
        it->done = true;
        end = it->text.len;
    }
    /* Adding 0 to a null pointer is not allowed in C. */
    part->ptr = it->at == 0 ? it->text.ptr : it->text.ptr + it->at;
    part->len = end - it->at;
    it->at = end + it->separator.len;
    return true;
}

/* The same without a `KrSplit`: `*at` is where the next part starts. After the last one it is `KR_NOT_FOUND`. `*part` has to
 * be the part before, except for the first one. */
KR_UNUSED KR_INLINE bool kr_split_part(KrStrView s, KrStrView separator, size_t* at, KrStrView* part) {
    size_t from = *at;
    if (from == KR_NOT_FOUND) return false;
    size_t last = from == 0 ? 0 : part->len;
    size_t end = separator.len > 0 ? kr_text_find_here(s, separator, from) : KR_NOT_FOUND;
    part->ptr = from == 0 ? s.ptr : s.ptr + from;
    if (end == KR_NOT_FOUND) {
        *at = end;
        part->len = s.len - from;
        return true;
    }
    size_t len = end - from;
    /* This changes no result, only the speed. Parts often have the same length. The processor guesses that it is so here, and
     * can start with the next part before it knows where this one ends. Without the empty `asm` the compiler would leave the
     * `if` out. */
    if (len == last) {
        __asm__("" : "+r"(last));
        len = last;
    }
    part->len = len;
    *at = from + len + separator.len;
    return true;
}

/* ---- Building text: `StringBuilder` is a `KrStr` that grows ---- */

/* Makes room for `extra` more bytes. The size at least doubles each time, so
 * adding many small pieces stays fast. Calling `kr_xrealloc` directly without
 * passing `&b->cap` lets the compiler keep `b->len` and `b->cap` in registers. */
KR_UNUSED static inline void kr_text_reserve(KrStr* b, size_t extra) {
    if (KR_UNLIKELY(extra > b->cap - b->len)) {
        if (KR_UNLIKELY(extra > SIZE_MAX - b->len)) kr_fatal("out of memory");
        size_t ncap = b->len + extra;
        if (b->cap <= SIZE_MAX / 2u && ncap < b->cap * 2u) ncap = b->cap * 2u;
        if (ncap < 16u) ncap = 16u;
        b->ptr = (uint8_t*)kr_xrealloc(b->ptr, b->cap, ncap);
        b->cap = ncap;
    }
}

/* An empty text with room for `bytes`, which is only a guess. Small blocks of memory have a multiple of 16 bytes anyway. A
 * large text starts with nothing and grows, as every other text does: for it, the few steps cost nothing, and a guess that is
 * much too large would cost memory. */
KR_UNUSED static inline KrStr kr_text_with_room(size_t bytes) {
    if (KR_UNLIKELY(bytes > 32768u)) return (KrStr){NULL, 0, 0};
    size_t cap = bytes > 16u ? (bytes + 15u) & ~(size_t)15u : 16u;
    return (KrStr){(uint8_t*)kr_xmalloc(cap), 0, cap};
}

/* The room for a value with a list or a map in it. Its text can get much longer than the guess. From a power of two it grows
 * to the same sizes as a text that starts with nothing. */
KR_UNUSED static inline size_t kr_text_power(size_t bytes) {
    if (bytes <= 24u) return 16u;
    return bytes > 32768u ? bytes : (size_t)1 << (64 - __builtin_clzll(bytes - 1u));
}

/* Leaves only the memory that a finished text needs. */
KR_UNUSED KR_NOINLINE static void kr_text_shrink(KrStr* b) {
    size_t cap = b->len > 16u ? (b->len + 15u) & ~(size_t)15u : 16u;
    if (b->cap > 512u) {
        b->ptr = (uint8_t*)kr_xrealloc(b->ptr, b->cap, cap);
    } else {
        uint8_t* p = (uint8_t*)kr_xmalloc(cap);
        for (size_t i = 0; i < cap; i += 16u) {
            memcpy(p + i, b->ptr + i, 16);
            /* So that this stays a loop. For so few bytes, a call of `memcpy` takes longer. */
            __asm__("" : "+r"(p));
        }
        kr_free(b->ptr, b->cap);
        b->ptr = p;
    }
    b->cap = cap;
}
/* Does that if the text has more memory than it would have after growing, which is the next power of two. A block above 64 KB
 * stays as it is: from 128 KB on, glibc remembers how large the freed blocks were. If they are smaller than what the next text
 * asks for, it gets new pages from Linux for each text, and twitter.json took 50 % longer. */
KR_UNUSED static inline void kr_text_fit(KrStr* b) {
    if (b->cap > 16u && b->cap <= 65536u && b->len <= (size_t)1 << (63 - __builtin_clzll(b->cap - 1u))) kr_text_shrink(b);
}
/* The same for a value with a list or a map in it. If it has grown, it has the right size already. */
KR_UNUSED static inline void kr_text_fit_open(KrStr* b) {
    if (b->len <= b->cap / 2u && b->cap > 16u && b->cap <= 65536u && (b->cap & (b->cap - 1u)) == 0) kr_text_shrink(b);
}

#if defined(__APPLE__)
/* Copies `len` bytes, 1 to 16. The first and the last ones may overlap, so there is no loop, and nothing outside is read or
 * written. It is a function of its own, because it stands behind every `push_str`: in each of those places, it would make a
 * program with many of them 20 % larger. */
KR_UNUSED KR_NOINLINE static void kr_text_copy_few(uint8_t* to, const uint8_t* from, size_t len) {
    if (len >= 8u) {
        uint64_t first = kr_text_8(from);
        uint64_t last = kr_text_8(from + len - 8u);
        memcpy(to, &first, 8);
        memcpy(to + len - 8u, &last, 8);
    } else if (len >= 4u) {
        uint32_t first;
        uint32_t last;
        memcpy(&first, from, 4);
        memcpy(&last, from + len - 4u, 4);
        memcpy(to, &first, 4);
        memcpy(to + len - 4u, &last, 4);
    } else {
        uint8_t first = from[0];
        uint8_t middle = from[len / 2u];
        uint8_t last = from[len - 1u];
        to[0] = first;
        to[len / 2u] = middle;
        to[len - 1u] = last;
    }
}
#endif

/* For a text that isn't empty. Most pieces are short, and for a word the `memcpy` of macOS takes twice as long. The one of Linux is
 * fast for them too: with this, a program with many `push_str` would take 60 % longer there on ARM and get 6 to 8 % larger. */
KR_UNUSED static inline void kr_text_copy(uint8_t* to, KrStrView s) {
#if defined(__APPLE__)
    if (!KR_FIXED(s.len) && s.len <= 16u) {
        kr_text_copy_few(to, s.ptr, s.len);
        return;
    }
#endif
    memcpy(to, s.ptr, s.len);
}

/* Adds text to the end. The text must not point into `b`. */
KR_UNUSED static inline void kr_text_add(KrStr* b, KrStrView s) {
    if (s.len == 0) return;
    kr_text_reserve(b, s.len);
    kr_text_copy(b->ptr + b->len, s);
    b->len += s.len;
}

/* Asks for no more bytes than the character has, so that a text with room for exactly `n` bytes can take them all. */
KR_UNUSED static inline void kr_text_add_char(KrStr* b, uint32_t c) {
    if (KR_LIKELY(c <= 0x7Fu)) {
        size_t len = b->len;
        if (KR_UNLIKELY(len == b->cap)) kr_text_reserve(b, 1u);
        b->ptr[len] = (uint8_t)c;
        b->len = len + 1u;
        return;
    }
    kr_text_reserve(b, 2u + (c > 0x7FFu) + (c > 0xFFFFu));
    b->len += kr_utf8_encode(c, b->ptr + b->len);
}

/* Writes a text at `at`, where there is room for it, and returns the place after it. */
KR_UNUSED static inline uint8_t* kr_text_write(uint8_t* at, KrStrView s) {
    if (s.len == 0) return at;
    kr_text_copy(at, s);
    return at + s.len;
}

/* The last `n` bytes of the `len` bytes before `end`, with zeros after them. `n` is below 8. */
KR_UNUSED static inline uint64_t kr_text_last(const uint8_t* end, size_t len, size_t n) {
    if (len >= 8u) return kr_text_8(end - 8) >> (8u * (7u - n)) >> 8;
    const uint8_t* at = end - n;
    if (n >= 4u) {
        uint32_t first;
        uint32_t last;
        memcpy(&first, at, 4);
        memcpy(&last, end - 4, 4);
        return first | (uint64_t)last << (8u * (n - 4u));
    }
    if (n == 0) return 0;
    return at[0] | (uint64_t)at[n / 2u] << (8u * (n / 2u)) | (uint64_t)at[n - 1u] << (8u * (n - 1u));
}

/* Adds a text as JSON: in quotes and with escapes. It is copied while the next byte that needs an escape is looked for. */
KR_UNUSED KR_INLINE void kr_text_add_quoted_here(KrStr* b, KrStrView s) {
    /* There is always room for the rest of the text, one more byte, and 8 bytes that are written too much. */
    const size_t more = 9u;
    const uint8_t* y = s.ptr;
    size_t left = s.len;
    kr_text_reserve(b, left + 1u + more);
    uint8_t* at = b->ptr + b->len;
    *at++ = '"';
    for (;;) {
        size_t n = 0; /* how many bytes come before the next escape */
        uint64_t marks = 0;
        for (; left >= 16u; y += 16, at += 16, left -= 16u) {
            KrSixteen bytes = kr_text_16(y);
            memcpy(at, &bytes, 16);
            marks = kr_text_special_marks(bytes);
            if (marks != 0) break;
        }
        if (marks != 0) {
            n = (size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT;
        } else {
            if (left >= 8u) {
                uint64_t bytes = kr_text_8(y);
                memcpy(at, &bytes, 8);
                marks = kr_text_near_special(bytes);
                n = marks != 0 ? (size_t)__builtin_ctzll(marks) >> 3 : 8u;
            }
            if (marks == 0) {
                uint64_t bytes = kr_text_last(y + left, s.len, left - n);
                memcpy(at + n, &bytes, 8);
                /* The zeros after the text are marked too. */
                marks = kr_text_near_special(bytes);
                n += marks != 0 ? (size_t)__builtin_ctzll(marks) >> 3 : 8u;
                if (n >= left) {
                    at += left;
                    break;
                }
            }
        }
        y += n;
        at += n;
        left -= n + 1u;

        uint8_t c = *y++;
        uint8_t letter = c < 32u ? (uint8_t)"\0\0\0\0\0\0\0\0btn\0fr\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"[c] : c;
        size_t len = (size_t)(at - b->ptr);
        size_t room = left + (letter != 0 ? 2u : 6u) + more;
        if (KR_UNLIKELY(b->cap - len < room)) {
            b->len = len;
            kr_text_reserve(b, room);
            at = b->ptr + len;
        }
        *at++ = '\\';
        if (letter != 0) {
            *at++ = letter;
        } else {
            memcpy(at, "u00", 3);
            at[3] = (uint8_t)('0' + (c >> 4));
            at[4] = (uint8_t)"0123456789abcdef"[c & 15u];
            at += 5;
        }
    }
    *at++ = '"';
    b->len = (size_t)(at - b->ptr);
}

/* The same as a function. In a program of several files, the others have one with the code inside, see `kr_rt_text_add_quoted`. */
KR_UNUSED static void kr_text_add_quoted(KrStr* b, KrStrView s) { kr_text_add_quoted_here(b, s); }

/* What comes in place of a byte, at most 6 bytes. */
typedef struct {
    char text[7];
    uint8_t len;
} KrInstead;

#if defined(KR_UTF8_FAST)
/* It copies the bytes while it looks at them, and then goes through all that it has found there. To look again after each one would
 * take up to five times as long. Of 64 bytes with one or two of them it makes one number: with four, the processor would have to
 * guess which one has the mark, and that made a text with one in 200 bytes three times as slow. */
KR_UTF8_CODE KR_NOINLINE static void kr_text_change_fast(KrStr* b, KrStrView s, const uint8_t* from, const KrInstead* with) {
    typedef uint64_t Both __attribute__((vector_size(16)));
    const size_t more = 24u; /* so many bytes can be written too much */
    KrBytes16 table = kr_utf8_load(from);
    const uint8_t* y = s.ptr;
    const uint8_t* end = y + s.len;
    size_t left = s.len;
    kr_text_reserve(b, left + left / 8u + more);
    uint8_t* at = b->ptr + b->len;
    while (left > 0) {
        size_t until = 0; /* it goes on in steps of 16 until so many are left */
        if (left >= 128u) {
            KrSixteen is[4];
            for (size_t k = 0; k < 4; k++) is[k] = (KrSixteen)kr_text_one_of(kr_utf8_load(y + 16u * k), table);
            memcpy(at, y, 64);
            if (kr_utf8_none((KrBytes16)(is[0] | is[1] | is[2] | is[3]))) {
                at += 64;
                y += 64;
                left -= 64u;
                continue;
            }
            uint64_t marks = kr_text_marks_64(is);
            uint64_t third = marks & (marks - 1u);
            third &= third - 1u;
            until = left - 64u;
            if (third == 0 && b->cap - (size_t)(at - b->ptr) >= 2u * 5u + left + more) {
                size_t done = 0;
                do {
                    size_t n = (size_t)__builtin_ctzll(marks);
                    const KrInstead* now = &with[y[n] & 15u];
                    at += n - done;
                    memcpy(at, now, 8);
                    at += now->len;
                    done = n + 1u;
                    memcpy(at, y + done, 64);
                    marks &= marks - 1u;
                } while (marks != 0);
                at += 64u - done;
                y += 64;
                left = until;
                continue;
            }
        }
        do {
            size_t step = left < 16u ? left : 16u;
            KrBytes16 bytes;
            if (left >= 16u) {
                bytes = kr_utf8_load(y);
            } else {
                uint64_t first = left >= 8u ? kr_text_8(y) : kr_text_last(end, s.len, left);
                uint64_t last = left > 8u ? kr_text_last(end, s.len, left - 8u) : 0;
                bytes = (KrBytes16)(Both){first, last};
            }
            memcpy(at, &bytes, 16);
            uint64_t marks = kr_text_marks((KrSixteen)kr_text_one_of(bytes, table));
            if (left < 16u) marks &= ((uint64_t)1 << (left << KR_TEXT_SHIFT)) - 1u; /* what stands behind the text doesn't count */
            if (marks != 0) {
                size_t len = (size_t)(at - b->ptr);
                if (KR_UNLIKELY(b->cap - len < 16u * 5u + left + more)) {
                    size_t extra = 0; /* each one can get 5 bytes longer */
                    for (uint64_t m = marks; m != 0; m &= m - 1u) extra += 5u;
                    if (b->cap - len < extra + left + more) {
                        b->len = len;
                        kr_text_reserve(b, extra + left + more);
                        at = b->ptr + len;
                    }
                }
                /* The pieces are copied with 16 bytes too, so near the end they come from here. Only what belongs to this block
                 * counts, the next one is written over the rest. */
                uint8_t near[32];
                const uint8_t* p = y;
                if (left < 32u) {
                    memcpy(near, &bytes, 16);
                    p = near;
                }
                size_t done = 0;
                do {
                    size_t n = (size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT;
                    const KrInstead* now = &with[p[n] & 15u];
                    memcpy(at, p + done, 16);
                    at += n - done;
                    memcpy(at, now, 8);
                    at += now->len;
                    done = n + 1u;
                    marks &= marks - 1u;
                } while (marks != 0);
                memcpy(at, p + done, 16);
                at -= done;
            }
            at += step;
            y += step;
            left -= step;
        } while (left > until);
    }
    b->len = (size_t)(at - b->ptr);
}
#endif

/* The same for processors without the instruction. */
KR_UNUSED static void kr_text_change_simple(KrStr* b, KrStrView s, const uint8_t* table, const KrInstead* with) {
    for (size_t start = 0;;) {
        size_t i = kr_text_next_of_simple(s, start, table);
        kr_text_add(b, (KrStrView){s.ptr + start, i - start});
        if (i == s.len) return;
        const KrInstead* now = &with[s.ptr[i] & 15u];
        kr_text_add(b, (KrStrView){(const uint8_t*)now->text, now->len});
        start = i + 1u;
    }
}

/* Adds a text with something else in place of a few bytes. They stand in `table` as for `kr_text_next_of`, and what comes instead
 * of them stands at the same places in `with`. */
KR_UNUSED static void kr_text_change(KrStr* b, KrStrView s, const uint8_t* table, const KrInstead* with) {
    if (s.len == 0) return;
#if defined(KR_UTF8_FAST)
    if (kr_utf8_can()) {
        kr_text_change_fast(b, s, table, with);
        return;
    }
#endif
    kr_text_change_simple(b, s, table, with);
}

KR_UNUSED static const uint8_t kr_text_not_in_html[16] = {[2] = '"', [6] = '&', [7] = '\'', [12] = '<', [14] = '>'};
KR_UNUSED static const KrInstead kr_text_in_html[16] = {
    [0] = {"\xEF\xBF\xBD", 3}, /* U+FFFD, because HTML can't have a zero byte */
    [2] = {"&quot;", 6},
    [6] = {"&amp;", 5},
    [7] = {"&#39;", 5},
    [12] = {"&lt;", 4},
    [14] = {"&gt;", 4},
};

/* Adds a text so that HTML shows it as it is. The same as `add_escaped` in stdlib/markdown/text.kr. */
KR_UNUSED static void kr_text_add_html(KrStr* b, KrStrView s) { kr_text_change(b, s, kr_text_not_in_html, kr_text_in_html); }

/* Adds a text with each `"` twice, for a value in quotes. The same as `add_doubled` in stdlib/csv/write.kr. It is never put into
 * the loop over the values: that made the ones without quotes, which don't come here, up to an eighth slower. */
KR_UNUSED KR_NOINLINE static void kr_text_add_doubled(KrStr* b, KrStrView s) {
    if (s.len - 1u < 8u) {
        /* The way below takes longer to start than this takes for a few bytes. */
        kr_text_reserve(b, 2u * s.len);
        uint8_t* at = b->ptr + b->len;
        for (size_t i = 0; i < s.len; i++) {
            const uint8_t c = s.ptr[i];
            const size_t again = c == '"';
            at[0] = c;
            at[again] = c;
            at += 1u + again;
        }
        b->len = (size_t)(at - b->ptr);
        return;
    }
    static const uint8_t quote[16] = {[0] = 255, [2] = '"'}; /* without the zero byte */
    static const KrInstead two[16] = {[2] = {"\"\"", 2}};
    kr_text_change(b, s, quote, two);
}

/* ---- Values at the end of a text ----
 *
 * If there is room for the longest one, the value is written into its place at once. Otherwise the text would
 * have to grow for bytes that it probably doesn't need. A whole number that `is_short` writes 8 bytes at most, see
 * `kr_fmt_short`. */
#define KR_TEXT_ADD(name, type, is_short)                                     \
    static void kr_text_add_grow_##name(KrStr* b, type v);                    \
    KR_UNUSED static void kr_text_add_##name(KrStr* b, type v) {              \
        if (KR_LIKELY(b->cap - b->len >= KR_FMT_MOST)) {                      \
            b->len += kr_fmt_##name(v, b->ptr + b->len);                      \
        } else {                                                              \
            kr_text_add_grow_##name(b, v);                                    \
        }                                                                     \
    }                                                                         \
    KR_UNUSED KR_NOINLINE static void kr_text_add_grow_##name(KrStr* b, type v) { \
        if ((is_short) && b->cap - b->len >= 8u) {                            \
            b->len += kr_fmt_##name(v, b->ptr + b->len);                      \
            return;                                                           \
        }                                                                     \
        uint8_t text[KR_FMT_MOST];                                            \
        KrStr made = {text, 0, KR_FMT_MOST};                                  \
        kr_text_add_##name(&made, v);                                         \
        kr_text_add(b, (KrStrView){text, made.len});                          \
    }
KR_TEXT_ADD(i64, int64_t, (uint64_t)v < 100000000u)
KR_TEXT_ADD(u64, uint64_t, v < 100000000u)
KR_TEXT_ADD(i128, kr_i128, false)
KR_TEXT_ADD(u128, kr_u128, false)
KR_TEXT_ADD(f32, float, false)
KR_TEXT_ADD(f64, double, false)

KR_UNUSED static inline void kr_text_add_bool(KrStr* b, bool v) {
    kr_text_add(b, v ? (KrStrView){(const uint8_t*)"true", 4} : (KrStrView){(const uint8_t*)"false", 5});
}

/* ---- Changing text ---- */

/* Replaces every `from`, going left to right. An empty `from` changes nothing. */
KR_UNUSED static KrStr kr_text_replace(KrStrView s, KrStrView from, KrStrView to) {
    if (from.len == 0) return kr_str_from_view(s);
    if (from.len == 1 && to.len == 1) {
        /* As many bytes as before, so each one is either copied or changed. */
        KrStr out = {NULL, 0, 0};
        kr_text_reserve(&out, s.len);
        out.len = s.len;
        uint8_t* restrict made = out.ptr;
        const uint8_t old = from.ptr[0];
        const uint8_t new = to.ptr[0];
        for (size_t i = 0; i < s.len; i++) made[i] = s.ptr[i] == old ? new : s.ptr[i];
        return out;
    }
    KrStr out = {NULL, 0, 0};
    size_t done = 0;
    for (;;) {
        size_t at = kr_text_find(s, from, done);
        if (at == KR_NOT_FOUND) break;
        kr_text_add(&out, (KrStrView){s.ptr + done, at - done});
        kr_text_add(&out, to);
        done = at + from.len;
    }
    if (done == 0) return kr_str_from_view(s);
    kr_text_add(&out, (KrStrView){s.ptr + done, s.len - done});
    return out;
}

/* Only A-Z and a-z change. Other letters, such as é, stay as they are. */
KR_UNUSED static KrStr kr_text_to_lower(KrStrView s) {
    KrStr out = kr_str_from_view(s);
    for (size_t i = 0; i < out.len; i++) {
        uint8_t b = out.ptr[i];
        out.ptr[i] = (uint8_t)(b + ((uint8_t)(b - 'A') < 26u ? 32u : 0u));
    }
    return out;
}

KR_UNUSED static KrStr kr_text_to_upper(KrStrView s) {
    KrStr out = kr_str_from_view(s);
    for (size_t i = 0; i < out.len; i++) {
        uint8_t b = out.ptr[i];
        out.ptr[i] = (uint8_t)(b - ((uint8_t)(b - 'a') < 26u ? 32u : 0u));
    }
    return out;
}

/* ---- Reading numbers ----
 *
 * The whole text has to be the number: no spaces, no `_`. floats.h says where the way to read floats is from. */

typedef enum KrParse {
    KR_PARSE_OK = 0,
    KR_PARSE_EMPTY,     /* there was no text */
    KR_PARSE_BAD,       /* it is not a number */
    KR_PARSE_TOO_LARGE, /* it is a number, but it does not fit */
} KrParse;

/* What is wrong with 8 bytes that should be digits: a bit in each byte that isn't one, and perhaps in the ones above it. */
KR_UNUSED static inline uint64_t kr_not_digits(uint64_t eight) {
    return ((eight + UINT64_C(0x4646464646464646)) | (eight - UINT64_C(0x3030303030303030))) & UINT64_C(0x8080808080808080);
}

/* The number that 8 digits make, with three multiplications instead of eight. The first digit is the lowest byte, and each
 * one is 0 to 9. */
KR_UNUSED static inline uint64_t kr_digits_number(uint64_t digits) {
    digits = digits * 10u + (digits >> 8); /* pairs, then all of them */
    uint64_t odd = (digits & UINT64_C(0x000000ff000000ff)) * UINT64_C(0x000f424000000064);
    uint64_t even = (digits >> 16 & UINT64_C(0x000000ff000000ff)) * UINT64_C(0x0000271000000001);
    return (odd + even) >> 32;
}

/* The same for the first `n` of 8 bytes, 1 to 8. The ones behind them can be anything. */
KR_UNUSED static inline uint64_t kr_first_digits(uint64_t eight, size_t n, uint64_t* wrong) {
    unsigned others = 64u - 8u * (unsigned)n;
    *wrong |= kr_not_digits(eight) << others;
    return kr_digits_number((eight - UINT64_C(0x3030303030303030)) << others); /* now there are zeros in front of them */
}

/* The number of `n` digits, at least 4, for `kr_parse_int`. Up to 19 digits, it reads the last 8 and the ones before them, and
 * the two can overlap. So all lengths take about the same time, and no loop ends at another place each time. */
KR_UNUSED __attribute__((noinline)) static KrParse kr_parse_digits(const uint8_t* at, size_t n, bool negative, int64_t* out) {
    const uint8_t* end = at + n;
    if (n <= 8u) {
        uint32_t first;
        uint32_t last;
        memcpy(&first, at, 4);
        memcpy(&last, end - 4, 4);
        unsigned others = 64u - 8u * (unsigned)n; /* so many bits stay 0 in front of the first digit */
        uint64_t eight = (uint64_t)first << others | (uint64_t)last << 32;
        uint64_t digits = eight - (UINT64_C(0x3030303030303030) << others);
        if (KR_UNLIKELY(((eight + UINT64_C(0x4646464646464646)) | digits) & UINT64_C(0x8080808080808080))) return KR_PARSE_BAD;
        int64_t small = (int64_t)kr_digits_number(digits);
        *out = negative ? -small : small;
        return KR_PARSE_OK;
    }
    uint64_t limit = (uint64_t)INT64_MAX + negative;
    uint64_t value = 0;
    if (KR_LIKELY(n <= 19u)) {
        uint64_t wrong = 0;
        if (n > 16u) {
            value = kr_first_digits(kr_text_8(at), n - 16u, &wrong) * 100000000u;
            at += n - 16u;
            n = 16u;
        }
        value += kr_first_digits(kr_text_8(at), n - 8u, &wrong);
        value = value * 100000000u + kr_first_digits(kr_text_8(end - 8), 8u, &wrong);
        if (KR_UNLIKELY(wrong != 0)) return KR_PARSE_BAD;
        if (KR_UNLIKELY(value > limit)) return KR_PARSE_TOO_LARGE;
    } else {
        bool too_large = false;
        for (; at < end; at++) {
            uint64_t digit = (uint64_t)(uint8_t)(*at - (uint8_t)'0');
            if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
            if (value > (limit - digit) / 10u) too_large = true;
            if (!too_large) value = value * 10u + digit;
        }
        if (too_large) return KR_PARSE_TOO_LARGE;
    }
    *out = (int64_t)(negative ? 0u - value : value);
    return KR_PARSE_OK;
}

/* An optional + or -, then digits. `out` is only set for KR_PARSE_OK. */
KR_UNUSED static inline KrParse kr_parse_int(KrStrView s, int64_t* out) {
    if (KR_UNLIKELY(s.len == 0)) return KR_PARSE_EMPTY;
    const uint8_t* at = s.ptr;
    const uint8_t* end = at + s.len;
    bool negative = *at == '-';
    if (negative || *at == '+') at++;
    size_t n = (size_t)(end - at);
    if (n > 3u) return kr_parse_digits(at, n, negative, out);
    if (KR_UNLIKELY(n == 0)) return KR_PARSE_BAD;
    int64_t value = 0;
    do {
        uint8_t digit = (uint8_t)(*at++ - (uint8_t)'0');
        if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
        value = value * 10 + digit;
    } while (at < end);
    *out = negative ? -value : value;
    return KR_PARSE_OK;
}

/* No number needs more digits than this (767) to find the nearest float. */
#define KR_FLOAT_DIGITS 800u

/* A whole number of up to 3072 bits, lowest part first. That is more than the
 * comparison below needs. */
#define KR_BIG_PARTS 96u

typedef struct KrBig {
    uint32_t part[KR_BIG_PARTS];
    size_t len;
} KrBig;

/* Multiplies by one number and adds another. */
KR_UNUSED static void kr_big_mul_add(KrBig* b, uint32_t by, uint32_t add) {
    uint64_t carry = add;
    for (size_t i = 0; i < b->len; i++) {
        carry += (uint64_t)b->part[i] * by;
        b->part[i] = (uint32_t)carry;
        carry >>= 32;
    }
    if (carry == 0) return;
    if (b->len == KR_BIG_PARTS) kr_fatal("number too large in parse_float");
    b->part[b->len++] = (uint32_t)carry;
}

KR_UNUSED static void kr_big_mul_power(KrBig* b, uint32_t base, int64_t power) {
    while (power > 0) {
        uint32_t by = 1;
        for (; power > 0 && by <= UINT32_MAX / base; power--) by *= base;
        kr_big_mul_add(b, by, 0);
    }
}

/* Whether digits * 10^power is nearer to the float above `below` than to `below`
 * itself. `below` is the nearest float for the first 19 digits, so these two are
 * the only possible answers.
 *
 * A float is m * 2^e, and halfway to the next one is (2m + 1) * 2^(e - 1). To
 * compare whole numbers, each power of 5 or 2 goes to the side where it is above
 * 0. The two sides are almost equal, so neither gets much longer than the digits. */
KR_UNUSED static bool kr_float_round_up(const char* digits, size_t n, int64_t power, double below) {
    uint64_t bits;
    memcpy(&bits, &below, sizeof(bits));
    int64_t e = (int64_t)(bits >> 52);
    uint64_t m = bits & ((UINT64_C(1) << 52) - 1u);
    if (e == 0) e = 1;
    else m |= UINT64_C(1) << 52;
    e -= 1075;

    KrBig number = {.len = 0};
    for (size_t i = 0; i < n;) {
        uint32_t by = 1;
        uint32_t add = 0;
        for (; i < n && by < 1000000000u; i++) {
            by *= 10u;
            add = add * 10u + (uint32_t)(digits[i] - '0');
        }
        kr_big_mul_add(&number, by, add);
    }
    uint64_t twice = 2u * m + 1u;
    KrBig half = {.part = {(uint32_t)twice, (uint32_t)(twice >> 32)}, .len = twice >> 32 == 0 ? 1u : 2u};
    kr_big_mul_power(power > 0 ? &number : &half, 5u, power > 0 ? power : -power);
    int64_t twos = power - (e - 1);
    kr_big_mul_power(twos > 0 ? &number : &half, 2u, twos > 0 ? twos : -twos);

    if (number.len != half.len) return number.len > half.len;
    for (size_t i = number.len; i > 0; i--) {
        if (number.part[i - 1u] != half.part[i - 1u]) return number.part[i - 1u] > half.part[i - 1u];
    }
    return m % 2u == 1u; /* exactly halfway: the even one */
}

/* Every power of ten that is exact as a float. */
KR_UNUSED static const double kr_exact_powers[23] = {
    1e0,  1e1,  1e2,  1e3,  1e4,  1e5,  1e6,  1e7,  1e8,  1e9,  1e10, 1e11,
    1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
};

/* The nearest float to w * 10^power, with an even last bit if two are equally near. inf if it is too large. */
KR_UNUSED static inline double kr_nearest_float(uint64_t w, int64_t power) {
    if (w <= UINT64_C(1) << 53 && power >= -22 && power <= 22) {
        /* Both numbers are exact as a float, so this rounds only once. */
        return power < 0 ? (double)w / kr_exact_powers[-power] : (double)w * kr_exact_powers[power];
    }
    if (w == 0 || power < -342) return 0.0;
    if (power > 308) return INFINITY;
    int zeros = __builtin_clzll(w);
    w <<= zeros;
    KrPower ten = kr_power_of_ten((int)power);
    if (power < 0) { /* rounded up, so that a number that is exact is found below */
        ten.low++;
        ten.high += ten.low == 0;
    }
    kr_u128 all = (kr_u128)ten.high * w + (uint64_t)(((kr_u128)ten.low * w) >> 64);
    uint64_t high = (uint64_t)(all >> 64);
    uint64_t low = (uint64_t)all;
    int top = (int)(high >> 63);
    int shift = top + 9;
    uint64_t m = high >> shift; /* the 53 bits of a float, and one more for rounding */
    int e = kr_log2_of_ten((int)power) + 63 + top - zeros + 1023; /* as in the bits of a float */
    if (e <= 0) {
        /* Close to 0, where a float has fewer bits. */
        if (e <= -63) return 0.0;
        m >>= 1 - e;
        m = (m + (m & 1u)) >> 1;
    } else {
        /* Exactly between two floats: only if nothing was cut off, and that needs a small power. */
        if (low <= 1u && power >= -4 && power <= 23 && (m & 3u) == 1u && m << shift == high) m--;
        m = (m + (m & 1u)) >> 1;
        m += (uint64_t)(e - 1) << 52; /* the highest bit of m adds 1 to it */
        if (m >= UINT64_C(0x7ff0000000000000)) return INFINITY;
    }
    double value;
    memcpy(&value, &m, sizeof(value));
    return value;
}

/* A number with more than 19 digits. `s` starts after its sign, and is known to be a number. `written` is what
 * comes after its `e`.
 *
 * It always stays a function of its own, as it needs almost 2 KB of stack. Inside a parser that calls itself,
 * such as the one of std/json, every level would need that much. */
KR_UNUSED KR_NOINLINE static double kr_nearest_float_long(KrStrView s, int64_t written) {
    char text[KR_FLOAT_DIGITS + 1u];
    size_t n = 0;
    int64_t power = written; /* the value is the kept digits, times 10 to this power */
    bool point = false;
    bool left_out = false; /* a digit other than 0 did not fit */
    for (size_t i = 0; i < s.len; i++) {
        uint8_t c = s.ptr[i];
        if (c == '.') {
            point = true;
            continue;
        }
        if (c < '0' || c > '9') break;
        if (n < KR_FLOAT_DIGITS) {
            if (n > 0 || c != '0') text[n++] = (char)c;
            if (point) power--;
        } else {
            if (c != '0') left_out = true;
            if (!point) power++;
        }
    }
    if (left_out) {
        /* Just above the kept digits. That is all that matters for rounding. */
        text[n++] = '1';
        power--;
    }
    /* Below 1e-324 the nearest float is 0. */
    if ((int64_t)n + power < -324) return 0.0;
    uint64_t start = 0;
    for (size_t i = 0; i < 19u; i++) start = start * 10u + (uint64_t)(text[i] - '0');
    int64_t start_power = power + (int64_t)n - 19;
    double value = kr_nearest_float(start, start_power);
    /* The number is between `start` and `start + 1`. */
    if (value == kr_nearest_float(start + 1u, start_power)) return value;
    return kr_float_round_up(text, n, power, value) ? nextafter(value, INFINITY) : value;
}

/* Reads digits, and adds them to the ones in `value`. */
KR_UNUSED static inline const uint8_t* kr_read_digits(const uint8_t* at, const uint8_t* end, uint64_t* value) {
    uint64_t v = *value;
    while (end - at >= 8) {
        uint64_t eight = kr_text_8(at);
        if (kr_not_digits(eight) != 0) break;
        v = v * 100000000u + kr_digits_number(eight - UINT64_C(0x3030303030303030));
        at += 8;
    }
    for (; at < end && (uint8_t)(*at - '0') <= 9u; at++) v = v * 10u + (uint8_t)(*at - '0');
    *value = v;
    return at;
}

/* Such as 3, -3.5, .5, 5. or 6.02e23, rounded to the nearest float. "inf" and
 * "nan" are not numbers here. A number too close to 0 becomes 0. `out` is only
 * set for KR_PARSE_OK. */
KR_UNUSED static KrParse kr_parse_float(KrStrView s, double* out) {
    if (s.len == 0) return KR_PARSE_EMPTY;
    const uint8_t* at = s.ptr;
    const uint8_t* end = at + s.len;
    bool negative = *at == '-';
    if (negative || *at == '+') at++;
    const uint8_t* first = at;
    uint64_t digits = 0; /* only right if there are at most 19 */
    at = kr_read_digits(at, end, &digits);
    ptrdiff_t count = at - first;
    int64_t power = 0;
    if (at < end && *at == '.') {
        const uint8_t* after = ++at;
        at = kr_read_digits(at, end, &digits);
        power = after - at;
        count += at - after;
    }
    if (count == 0) return KR_PARSE_BAD;

    int64_t written = 0;
    if (at < end) {
        if (*at != 'e' && *at != 'E') return KR_PARSE_BAD;
        at++;
        bool negative_power = at < end && *at == '-';
        if (at < end && (*at == '-' || *at == '+')) at++;
        if (at == end) return KR_PARSE_BAD;
        for (; at < end; at++) {
            uint8_t digit = (uint8_t)(*at - '0');
            if (digit > 9u) return KR_PARSE_BAD;
            /* Far more than any text has digits, so stopping here is safe. */
            if (written < INT64_C(100000000000000000)) written = written * 10 + digit;
        }
        if (negative_power) written = -written;
        power += written;
    }

    if (KR_UNLIKELY(count > 19)) {
        /* Zeros at the start don't count. */
        for (const uint8_t* c = first; c < end && (*c == '0' || *c == '.'); c++) count -= *c == '0';
    }
    double value = KR_LIKELY(count <= 19)
        ? kr_nearest_float(digits, power)
        : kr_nearest_float_long((KrStrView){first, (size_t)(end - first)}, written);
    if (isinf(value)) return KR_PARSE_TOO_LARGE;
    *out = negative ? -value : value;
    return KR_PARSE_OK;
}

/* The nearest float to the number that `digits` make, with the last `behind` of them behind the point. For std/json, which has
 * already read the digits. */
KR_UNUSED KR_NOINLINE static double kr_float_of_digits(uint64_t digits, size_t behind) {
    return kr_nearest_float(digits, -(int64_t)behind);
}

/* The number with the same digits as `v`: 0.1 for 0.1f, and not 0.10000000149011612. For std/json too. */
KR_UNUSED KR_NOINLINE static double kr_float_of_f32(float v) {
    float size = fabsf(v);
    if (!isfinite(v) || (size < 1e8f && size == (float)(uint32_t)size)) return (double)v;
    KrDecimal d = kr_shortest_f32(v);
    return copysign(kr_nearest_float(d.digits, d.power), (double)v);
}

#endif
