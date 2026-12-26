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

/* Where `needle` first starts in `s`, at offset `from` or later. An empty needle
 * is found at `from`. */
KR_UNUSED static size_t kr_text_find(KrStrView s, KrStrView needle, size_t from) {
    if (from > s.len || needle.len > s.len - from) return KR_NOT_FOUND;
    if (needle.len == 0) return from;
    const uint8_t* x = needle.ptr;
    const uint8_t* y = s.ptr + from;
    size_t m = needle.len;
    size_t last = s.len - from - m; /* the last place where it could start */

    if (m == 1) {
        const uint8_t* at = (const uint8_t*)memchr(y, x[0], last + 1u);
        return at == NULL ? KR_NOT_FOUND : (size_t)(at - s.ptr);
    }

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

    size_t j = 0;
    size_t known = 0; /* this many bytes at the start already match */
    while (j <= last) {
        if (known == 0) {
            /* Jump to the next place where the first byte we compare is right. */
            const uint8_t* at = (const uint8_t*)memchr(y + j + cut, x[cut], last - j + 1u);
            if (at == NULL) return KR_NOT_FOUND;
            j = (size_t)(at - y) - cut;
        }
        size_t i = cut > known ? cut : known;
        while (i < m && x[i] == y[j + i]) i++;
        if (i < m) {
            j += i - cut + 1u;
            known = 0;
            continue;
        }
        i = cut;
        while (i > known && x[i - 1u] == y[j + i - 1u]) i--;
        if (i <= known) return from + j;
        j += period;
        known = repeats ? m - period : 0;
    }
    return KR_NOT_FOUND;
}

KR_UNUSED static inline bool kr_text_contains(KrStrView s, KrStrView needle) {
    return kr_text_find(s, needle, 0) != KR_NOT_FOUND;
}

KR_UNUSED static inline bool kr_text_starts_with(KrStrView s, KrStrView start) {
    if (start.len == 0) return true;
    return start.len <= s.len && memcmp(s.ptr, start.ptr, start.len) == 0;
}

KR_UNUSED static inline bool kr_text_ends_with(KrStrView s, KrStrView end) {
    if (end.len == 0) return true;
    return end.len <= s.len && memcmp(s.ptr + (s.len - end.len), end.ptr, end.len) == 0;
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
    if (it->separator.len > 0) end = kr_text_find(it->text, it->separator, it->at);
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

/* The same without a `KrSplit`: `*at` is where the next part starts. After the last one it is `KR_NOT_FOUND`. */
KR_UNUSED static bool kr_split_part(KrStrView s, KrStrView separator, size_t* at, KrStrView* part) {
    if (*at == KR_NOT_FOUND) return false;
    KrSplit it = {.text = s, .separator = separator, .at = *at, .done = false};
    kr_split_next(&it, part);
    *at = it.done ? KR_NOT_FOUND : it.at;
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

/* Adds text to the end. The text must not point into `b`. */
KR_UNUSED static inline void kr_text_add(KrStr* b, KrStrView s) {
    if (s.len == 0) return;
    kr_text_reserve(b, s.len);
    memcpy(b->ptr + b->len, s.ptr, s.len);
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

/* ---- Changing text ---- */

/* Replaces every `from`, going left to right. An empty `from` changes nothing. */
KR_UNUSED static KrStr kr_text_replace(KrStrView s, KrStrView from, KrStrView to) {
    if (from.len == 0) return kr_str_from_view(s);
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
 * The whole text has to be the number: no spaces, no `_`. */

typedef enum KrParse {
    KR_PARSE_OK = 0,
    KR_PARSE_EMPTY,     /* there was no text */
    KR_PARSE_BAD,       /* it is not a number */
    KR_PARSE_TOO_LARGE, /* it is a number, but it does not fit */
} KrParse;

/* An optional + or -, then digits. `out` is only set for KR_PARSE_OK. */
KR_UNUSED static inline KrParse kr_parse_int(KrStrView s, int64_t* out) {
    size_t len = s.len;
    if (KR_UNLIKELY(len == 0)) return KR_PARSE_EMPTY;
    const uint8_t* p = s.ptr;
    uint8_t first = p[0];
    bool negative = first == '-';
    size_t i = (negative || first == '+') ? 1u : 0u;
    size_t digits = len - i;
    if (KR_UNLIKELY(digits == 0)) return KR_PARSE_BAD;
    /* Up to 18 decimal digits (max 999,999,999,999,999,999 < INT64_MAX) never overflow int64. */
    if (KR_LIKELY(digits <= 18u)) {
        uint64_t value = 0;
        const uint8_t* cur = p + i;
        const uint8_t* end = p + len;
        do {
            uint64_t digit = (uint64_t)(uint8_t)(*cur++ - (uint8_t)'0');
            if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
            value = value * 10u + digit;
        } while (cur < end);
        *out = (int64_t)(negative ? 0u - value : value);
        return KR_PARSE_OK;
    }
    uint64_t limit = (uint64_t)INT64_MAX + (negative ? 1u : 0u);
    uint64_t value = 0;
    bool too_large = false;
    for (; i < len; i++) {
        uint64_t digit = (uint64_t)(uint8_t)(p[i] - (uint8_t)'0');
        if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
        if (value > (limit - digit) / 10u) too_large = true;
        if (!too_large) value = value * 10u + digit;
    }
    if (too_large) return KR_PARSE_TOO_LARGE;
    *out = (int64_t)(negative ? 0u - value : value);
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

/* Such as 3, -3.5, .5, 5. or 6.02e23, rounded to the nearest float. "inf" and
 * "nan" are not numbers here. A number too close to 0 becomes 0. `out` is only
 * set for KR_PARSE_OK.
 *
 * `strtod` only gets the first 19 digits, with no decimal point: 12.5 becomes
 * 125e-1. It reads "1.5" by the system's language settings, and on macOS 27 some
 * numbers with hundreds of digits make it stop the whole program.
 *
 * It always stays a function of its own, as it needs almost 2 KB of stack.
 * Inside a parser that calls itself, such as the one of std/json, every level
 * would need that much. Clang avoids that, but then the parser gets slower. */
KR_UNUSED KR_NOINLINE static KrParse kr_parse_float(KrStrView s, double* out) {
    if (s.len == 0) return KR_PARSE_EMPTY;
    char text[KR_FLOAT_DIGITS + 1u];
    size_t n = 0;
    int64_t power = 0; /* the value is the kept digits, times 10 to this power */
    bool negative = s.ptr[0] == '-';
    size_t i = negative || s.ptr[0] == '+' ? 1u : 0u;
    bool any_digit = false;
    bool point = false;
    bool left_out = false; /* a digit other than 0 did not fit */
    for (; i < s.len; i++) {
        uint8_t c = s.ptr[i];
        if (c == '.' && !point) {
            point = true;
            continue;
        }
        if (c < '0' || c > '9') break;
        any_digit = true;
        if (n < KR_FLOAT_DIGITS) {
            if (n > 0 || c != '0') text[n++] = (char)c;
            if (point) power--;
        } else {
            if (c != '0') left_out = true;
            if (!point) power++;
        }
    }
    if (!any_digit) return KR_PARSE_BAD;

    if (i < s.len) {
        if (s.ptr[i] != 'e' && s.ptr[i] != 'E') return KR_PARSE_BAD;
        i++;
        bool negative_power = i < s.len && s.ptr[i] == '-';
        if (i < s.len && (s.ptr[i] == '-' || s.ptr[i] == '+')) i++;
        if (i == s.len) return KR_PARSE_BAD;
        int64_t written = 0;
        for (; i < s.len; i++) {
            uint8_t c = s.ptr[i];
            if (c < '0' || c > '9') return KR_PARSE_BAD;
            /* Far more than any text has digits, so stopping here is safe. */
            if (written < INT64_C(100000000000000000)) written = written * 10 + (c - '0');
        }
        power += negative_power ? -written : written;
    }

    double value = 0.0;
    if (n > 0 && left_out) {
        /* Just above the kept digits. That is all that matters for rounding. */
        text[n++] = '1';
        power--;
    }
    /* Below 1e-324 the nearest float is 0. */
    if (n > 0 && (int64_t)n + power >= -324) {
        size_t first = n < 19u ? n : 19u;
        int64_t first_power = power + (int64_t)(n - first);
        char start[48];
        memcpy(start, text, first);
        snprintf(start + first, sizeof(start) - first, "e%d", first_power < 400 ? (int)first_power : 400);
        value = strtod(start, NULL);
        if (!isinf(value) && n > first && kr_float_round_up(text, n, power, value)) {
            value = nextafter(value, INFINITY);
        }
        if (isinf(value)) return KR_PARSE_TOO_LARGE;
    }
    *out = negative ? -value : value;
    return KR_PARSE_OK;
}

#endif
