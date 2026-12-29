
#ifndef KR_STD_JSON
#define KR_STD_JSON

/* ---- std/json: texts with escapes, and names ---- */

/* What a letter after a backslash stands for in JSON. 0 for `u`, and for one that is wrong. */
KR_UNUSED static inline uint8_t kr_json_escape(uint8_t letter) {
    switch (letter) {
        case '"':
        case '\\':
        case '/': return letter;
        case 'n': return '\n';
        case 't': return '\t';
        case 'r': return '\r';
        case 'b': return '\b';
        case 'f': return '\f';
        default: return 0;
    }
}

/* The four digits of an escape, or a number above 0xffff if one of them is wrong. */
KR_UNUSED static inline uint32_t kr_json_four(const uint8_t* at) {
    uint32_t code = 0;
    uint32_t wrong = 0;
    for (size_t i = 0; i < 4u; i++) {
        uint8_t digit = (uint8_t)(at[i] - '0');
        uint8_t letter = (uint8_t)((at[i] | 32u) - 'a');
        wrong |= digit > 9u && letter > 5u;
        code = code << 4 | (digit <= 9u ? digit : letter + 10u);
    }
    return code | wrong << 16;
}

/* Adds the text from `at` on, which is inside of quotes, to `b`, with a character for each escape. It copies the bytes while it looks
 * for the next one. Returns where it stops: at the closing quote, at an escape that is wrong or only half of a character, at a control
 * character, or at any character in the last 32 bytes. std/json does the rest, and knows what is wrong. */
KR_UNUSED KR_NOINLINE static size_t kr_json_add_text(KrStrView s, size_t at, KrStr* b) {
    if (s.len < 32u || at > s.len - 32u) return at;
    const uint8_t* from = s.ptr + at;
    const uint8_t* last = s.ptr + s.len - 32u;
    kr_text_reserve(b, 64u);
    uint8_t* to = b->ptr + b->len;
    const uint8_t* most = b->ptr + b->cap - 32u; /* up to here there is room for 16 bytes more, or for an escape */
    while (from <= last) {
        if (KR_UNLIKELY(to > most)) {
            b->len = (size_t)(to - b->ptr);
            kr_text_reserve(b, 64u);
            to = b->ptr + b->len;
            most = b->ptr + b->cap - 32u;
        }
        KrSixteen bytes = kr_text_16(from);
        memcpy(to, &bytes, 16);
        uint64_t marks = kr_text_special_marks(bytes);
        /* A branch, not a number that is 16 or less: with that, each round would have to wait for the one before. */
        if (KR_LIKELY(marks == 0)) {
            from += 16;
            to += 16;
            continue;
        }
        size_t n = (size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT;
        from += n;
        to += n;
        if (*from != '\\') goto end;
        if (from > last) break;
        uint8_t c = kr_json_escape(from[1]);
        if (KR_LIKELY(c != 0)) {
            *to++ = c;
            from += 2;
            continue;
        }
        uint32_t code = from[1] == 'u' ? kr_json_four(from + 2) : 0xffffffu;
        if (code > 0xffffu) goto end;
        if (code >= 0xd800u && code <= 0xdfffu) {
            /* Two halves of a character, each written as an escape. */
            uint32_t half = from[6] == '\\' && from[7] == 'u' ? kr_json_four(from + 8) : 0;
            if (code > 0xdbffu || half < 0xdc00u || half > 0xdfffu) goto end;
            code = 0x10000u + ((code - 0xd800u) << 10) + (half - 0xdc00u);
            from += 6;
        }
        to += kr_utf8_encode(code, to);
        from += 6;
    }
    /* Not between the bytes of one character. */
    while ((*from & 0xc0u) == 0x80u) {
        from--;
        to--;
    }
end:
    b->len = (size_t)(to - b->ptr);
    return (size_t)(from - s.ptr);
}

/* Adds a name in quotes, with the byte `before` in front of it and a colon after it. Most names are short and need no escape. */
KR_UNUSED KR_NOINLINE static void kr_json_add_name(KrStr* b, uint8_t before, KrStrView name) {
    size_t len = name.len;
    if (KR_LIKELY(len <= 16u)) {
        uint64_t first;
        uint64_t last;
        uint64_t marks;
        if (len >= 8u) {
            first = kr_text_8(name.ptr);
            last = kr_text_8(name.ptr + len - 8u);
            marks = kr_text_near_special(first) | kr_text_near_special(last);
        } else {
            /* The zeros after the name are no bytes of it. */
            first = last = kr_text_last(name.ptr + len, len, len);
            marks = kr_text_near_special(first | 0x2020202020202020u << (8u * len));
        }
        if (KR_LIKELY(marks == 0)) {
            kr_text_reserve(b, 20u);
            uint8_t* at = b->ptr + b->len;
            at[0] = before;
            at[1] = '"';
            memcpy(at + 2, &first, 8);
            if (len >= 8u) memcpy(at + len - 6u, &last, 8);
            at[len + 2u] = '"';
            at[len + 3u] = ':';
            b->len += len + 4u;
            return;
        }
    }
    kr_text_add_char(b, before);
    kr_text_add_quoted(b, name);
    kr_text_add_char(b, ':');
}

/* Reads a text without escapes that ends in the 16 bytes from `start` on, into `out`, which is empty. Returns the place after its
 * quote, or 0 if this is no such text, or 1 if the text is longer and has nothing special in these 16 bytes. The place after a quote is
 * never 1. It always copies 16 bytes, and a block is never smaller than that. */
KR_UNUSED static size_t kr_json_short(KrStrView s, size_t start, KrStr* out) {
    if (KR_UNLIKELY(s.len < 16u || start > s.len - 16u)) return 0;
    KrSixteen bytes = kr_text_16(s.ptr + start);
    uint64_t marks = kr_text_special_marks(bytes);
    if (marks == 0) return 1u;
    size_t len = (size_t)__builtin_ctzll(marks) >> KR_TEXT_SHIFT;
    if (s.ptr[start + len] != '"') return 0;
    if (len > 0) {
        out->ptr = (uint8_t*)kr_xmalloc(16u);
        memcpy(out->ptr, &bytes, 16);
        out->len = len;
        out->cap = 16u;
    }
    return start + len + 1u;
}

/* The place of the next byte from `at` on that is no space, or the end of the text. The runs of spaces in a text are often alike. So
 * this only has branches, which the processor can guess, and the next step doesn't wait for a number that comes out of this one. */
KR_UNUSED static size_t kr_json_spaces_end(KrStrView s, size_t at) {
    while (at < s.len) {
        uint8_t b = s.ptr[at];
        if (b != ' ' && b != '\n' && b != '\r' && b != '\t') return at;
        at++;
        if (b != '\n') continue;
        while (s.len - at >= 8u && kr_text_8(s.ptr + at) == 0x2020202020202020u) at += 8u;
        uint32_t four;
        if (s.len - at >= 4u && (memcpy(&four, s.ptr + at, 4), four == 0x20202020u)) at += 4u;
    }
    return at;
}

#endif
