/* ============================================================================
 * std/str: searching, changing and reading text
 *
 * Needs KRAKEN_RUNTIME_H before it. Only programs that use the module get it.
 *
 * - Results that own memory are a `KrStr` and are freed with `kr_str_drop`.
 * - A position is a byte offset. Searching valid UTF-8 for valid UTF-8 can only
 *   match between two characters, so such an offset is always safe to cut at.
 * - Nothing here depends on the system's language settings (its locale).
 * - Every function takes time in proportion to its input, whatever the input is.
 * ============================================================================ */
#ifndef KR_STD_TEXT
#define KR_STD_TEXT

#define KR_NOT_FOUND SIZE_MAX

/* ---- UTF-8 ---- */

/* The offset of the first byte that is not part of valid UTF-8, or `len`. */
KR_UNUSED static size_t kr_utf8_valid_up_to(const uint8_t* p, size_t len) {
    size_t i = 0;
    while (i < len) {
        uint8_t b = p[i];
        if (b < 0x80u) {
            /* Most text is ASCII, so skip 8 bytes at a time. */
            uint64_t word;
            while (len - i >= sizeof(word)) {
                memcpy(&word, p + i, sizeof(word));
                if ((word & UINT64_C(0x8080808080808080)) != 0) break;
                i += sizeof(word);
            }
            while (i < len && p[i] < 0x80u) i++;
            continue;
        }
        /* The second byte has a smaller range after some first bytes. That rules
         * out codes that are too long, surrogates, and codes above 10FFFF. */
        size_t extra;
        uint8_t low = 0x80u;
        uint8_t high = 0xBFu;
        if (b >= 0xC2u && b <= 0xDFu) {
            extra = 1;
        } else if (b >= 0xE0u && b <= 0xEFu) {
            extra = 2;
            if (b == 0xE0u) low = 0xA0u;
            if (b == 0xEDu) high = 0x9Fu;
        } else if (b >= 0xF0u && b <= 0xF4u) {
            extra = 3;
            if (b == 0xF0u) low = 0x90u;
            if (b == 0xF4u) high = 0x8Fu;
        } else {
            return i;
        }
        if (len - i <= extra) return i;
        if (p[i + 1] < low || p[i + 1] > high) return i;
        for (size_t k = 2; k <= extra; k++) {
            if ((p[i + k] & 0xC0u) != 0x80u) return i;
        }
        i += extra + 1u;
    }
    return len;
}

KR_UNUSED static inline bool kr_utf8_valid(KrStrView s) {
    return kr_utf8_valid_up_to(s.ptr, s.len) == s.len;
}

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

/* ---- Building text: `StringBuilder` is a `KrStr` that grows ---- */

/* Makes room for `extra` more bytes. The size at least doubles each time, so
 * adding many small pieces stays fast. */
KR_UNUSED static void kr_text_reserve(KrStr* b, size_t extra) {
    if (extra <= b->cap - b->len) return;
    if (extra > SIZE_MAX - b->len) kr_panic("out of memory");
    size_t cap = b->len + extra;
    if (b->cap <= SIZE_MAX / 2u && cap < b->cap * 2u) cap = b->cap * 2u;
    if (cap < 16u) cap = 16u;
    b->ptr = (uint8_t*)kr_xrealloc(b->ptr, b->cap, cap);
    b->cap = cap;
}

/* Adds text to the end. The text must not point into `b`. */
KR_UNUSED static inline void kr_text_add(KrStr* b, KrStrView s) {
    if (s.len == 0) return;
    kr_text_reserve(b, s.len);
    memcpy(b->ptr + b->len, s.ptr, s.len);
    b->len += s.len;
}

KR_UNUSED static inline void kr_text_add_char(KrStr* b, uint32_t c) {
    kr_text_reserve(b, 4u);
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
KR_UNUSED static KrParse kr_parse_int(KrStrView s, int64_t* out) {
    if (s.len == 0) return KR_PARSE_EMPTY;
    bool negative = s.ptr[0] == '-';
    size_t i = negative || s.ptr[0] == '+' ? 1u : 0u;
    if (i == s.len) return KR_PARSE_BAD;
    uint64_t limit = (uint64_t)INT64_MAX + (negative ? 1u : 0u);
    uint64_t value = 0;
    bool too_large = false;
    for (; i < s.len; i++) {
        uint64_t digit = (uint64_t)s.ptr[i] - '0';
        if (digit > 9u) return KR_PARSE_BAD;
        if (value > (limit - digit) / 10u) too_large = true;
        if (!too_large) value = value * 10u + digit;
    }
    if (too_large) return KR_PARSE_TOO_LARGE;
    *out = (int64_t)(negative ? 0u - value : value);
    return KR_PARSE_OK;
}

/* No number needs more digits than this (767) to find the nearest float. */
#define KR_FLOAT_DIGITS 800u

/* Such as 3, -3.5, .5, 5. or 6.02e23, rounded to the nearest float. "inf" and
 * "nan" are not numbers here. A number too close to 0 becomes 0. `out` is only
 * set for KR_PARSE_OK.
 *
 * `strtod` rounds correctly, but it reads "1.5" by the system's language
 * settings, and very long numbers can take it minutes. So it only gets the digits
 * that matter, with no decimal point: 12.5 becomes 125e-1. */
KR_UNUSED static KrParse kr_parse_float(KrStrView s, double* out) {
    if (s.len == 0) return KR_PARSE_EMPTY;
    char text[KR_FLOAT_DIGITS + 32u];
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
    if (n > 0) {
        if (left_out) {
            /* Just above the kept digits. That is all that matters for rounding. */
            text[n++] = '1';
            power--;
        }
        if (power > 5000) power = 5000;
        if (power < -5000) power = -5000;
        snprintf(text + n, sizeof(text) - n, "e%d", (int)power);
        value = strtod(text, NULL);
        if (isinf(value)) return KR_PARSE_TOO_LARGE;
    }
    *out = negative ? -value : value;
    return KR_PARSE_OK;
}

#endif
