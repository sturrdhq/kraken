/* `sort(&mut texts)` for a list of `str` or `&str`, written out once for each of the two: ITEM_X and the ending _X are filled in.
 * Equal texts are the same in every way, so nobody sees which of them comes first. Comparing can't crash, and it can't
 * contradict itself. So a text can stay outside of the list for a moment, and nothing here needs more memory.
 *
 * It is a quicksort like the unstable sort of Rust: a part is split without a guess of the processor, and each text moves
 * once in each step. What is different is how texts are compared. Most of the time goes into reading them again and again, and
 * after some splits, all texts of a part begin in the same way. So each part has a number `skip`: that many bytes are the
 * same in all of its texts, and nobody reads them again. From there on, the next 8 bytes of a text are one number, its
 * key. Only if two keys are the same, the rest is read. */
#define KR_SMALL_X 32

KR_UNUSED static inline uint64_t kr_8_X(const uint8_t* p) {
    uint64_t x;
    memcpy(&x, p, 8);
    return x;
}
/* How the keys of a part can be read. LONG: each text has 8 bytes or more. ALIGNED: the others begin at an address that can be
 * divided by 8, so all of such a text is in one word of memory. LOOSE: they begin anywhere, or there is an empty one. */
enum { KR_LONG_X, KR_ALIGNED_X, KR_LOOSE_X };

/* The key: the 8 bytes from `skip` on, and zeros for what is missing at the end of a text. The length of a short text can't be
 * guessed, so there is no `if` on it: words of 2 to 10 letters take 165 cycles instead of 280 in a list of 200,000. */
#if defined(KR_SANITIZER_ACTIVE)
/* The checkers would report the bytes around a short text. */
KR_UNUSED static uint64_t kr_key_X(const ITEM_X* t, size_t skip, int kind) {
    uint8_t bytes[8] = {0};
    size_t n = t->len - skip;
    (void)kind;
    if (n != 0) memcpy(bytes, t->ptr + skip, n < 8 ? n : 8);
    return __builtin_bswap64(kr_8_X(bytes));
}
#else
/* For a text of any length: the one or two whole words of memory that have a byte of it. A word never lies in two pages, so
 * nothing is read that the program may not read. What isn't part of the text goes away. */
KR_INLINE uint64_t kr_key_any_X(const uint8_t* p, size_t n) {
    static const uint64_t zeros[2] = {0, 0};
    size_t m = n < 8 ? n : 8;
    uintptr_t at = __builtin_unpredictable(n == 0) ? (uintptr_t)(zeros + 1) : (uintptr_t)p;
    const uint8_t *first = (const uint8_t*)(at & ~(uintptr_t)7), *last = (const uint8_t*)((at + m - 1) & ~(uintptr_t)7);
    __asm__("" : "+r"(first), "+r"(last)); /* so that the compiler doesn't conclude anything from where the text ends */
    uint64_t x = kr_8_X(first) >> (at * 8 & 63) | kr_8_X(last) << 1 << (~(at * 8) & 63);
    return __builtin_bswap64(x) & ~(uint64_t)0 << (-(8 * m) & 63);
}
KR_INLINE uint64_t kr_key_X(const ITEM_X* t, size_t skip, int kind) {
    size_t len = t->len, end = len < skip + 8 ? len : skip + 8, cut = 4 * (skip + 8 - end);
    if (kind == KR_LOOSE_X) return kr_key_any_X(t->ptr + skip, len - skip);
    /* The last 8 bytes that count are all in the text. What is in front of `skip` goes away. */
    if (kind == KR_LONG_X) return __builtin_bswap64(kr_8_X(t->ptr + end - 8)) << cut << cut;
    const uint8_t* p = t->ptr + (end < 8 ? 8 : end) - 8;
    __asm__("" : "+r"(p));
    size_t behind = len < 8 ? 8 - len : 0;
    return __builtin_bswap64(kr_8_X(p)) >> 8 * behind << cut << cut;
}
#endif

/* How many bytes two texts have in common, if their keys at `skip` are the same. */
KR_INLINE size_t kr_common_X(const ITEM_X* a, const ITEM_X* b, size_t skip) {
    size_t n = a->len < b->len ? a->len : b->len, at = skip + 8;
    if (at >= n) return n;
    const uint8_t *p = a->ptr, *q = b->ptr;
    for (; at + 32 <= n; at += 32) {
        const uint8_t *s = p + at, *t = q + at;
        uint64_t first = (kr_8_X(s) ^ kr_8_X(t)) | (kr_8_X(s + 8) ^ kr_8_X(t + 8));
        if ((first | (kr_8_X(s + 16) ^ kr_8_X(t + 16)) | (kr_8_X(s + 24) ^ kr_8_X(t + 24))) != 0) break;
    }
    for (;; at += 8) {
        if (at + 8 > n) at = n - 8;
        uint64_t x = kr_8_X(p + at) ^ kr_8_X(q + at);
        if (x != 0) return at + (size_t)__builtin_ctzll(x) / 8;
        if (at + 8 == n) return n;
    }
}
KR_UNUSED KR_NOINLINE static size_t kr_common_call_X(const ITEM_X* a, const ITEM_X* b, size_t skip) { return kr_common_X(a, b, skip); }

/* The same from the start, for any two. */
KR_UNUSED static size_t kr_common_all_X(const ITEM_X* a, const ITEM_X* b) {
    uint64_t x = kr_key_X(a, 0, KR_LOOSE_X) ^ kr_key_X(b, 0, KR_LOOSE_X);
    if (x == 0) return kr_common_call_X(a, b, 0);
    size_t n = a->len < b->len ? a->len : b->len, same = (size_t)__builtin_clzll(x) / 8;
    return same < n ? same : n;
}

/* Whether `a` comes before `b`, if they are the same up to `from`. */
KR_INLINE bool kr_less_from_X(const ITEM_X* a, const ITEM_X* b, size_t from) {
    size_t n = a->len < b->len ? a->len : b->len;
    int order = from < n ? kr_memcmp(a->ptr + from, b->ptr + from, n - from) : 0;
    bool is_shorter = a->len < b->len;
    return __builtin_unpredictable(order != 0) ? order < 0 : is_shorter;
}
KR_UNUSED static inline bool kr_less_X(const ITEM_X* a, const ITEM_X* b, size_t skip, int kind) {
    uint64_t x = kr_key_X(a, skip, kind), y = kr_key_X(b, skip, kind);
    return x != y ? x < y : kr_less_from_X(a, b, skip + 8);
}
/* The same for the innermost loop. `x` and `y` are the keys. */
KR_INLINE bool kr_less_with_X(const ITEM_X* a, uint64_t x, const ITEM_X* b, uint64_t y, size_t skip) {
    return x < y || (x == y && kr_less_from_X(a, b, skip + 8));
}

/* How many bytes all texts of a part have in common. `differ` has the bits in which some key at `skip` isn't `key`, the one of
 * a text of the part. This only looks at the 8 bytes of the key. A zero in it can also be the end of the text. */
KR_UNUSED static size_t kr_shared_X(uint64_t key, uint64_t differ, size_t skip) {
    size_t same = differ == 0 ? 8 : (size_t)__builtin_clzll(differ) / 8;
    for (size_t i = 0; i < same; i++) {
        if ((uint8_t)(key >> (56 - 8 * i)) == 0) return skip + i;
    }
    return skip + same;
}

KR_UNUSED static inline void kr_swap_X(ITEM_X* a, ITEM_X* b) {
    ITEM_X c = *a;
    *a = *b;
    *b = c;
}

/* For a part that is split badly again and again. */
KR_UNUSED static void kr_heap_down_X(ITEM_X* v, size_t n, size_t at, size_t skip, int kind) {
    for (size_t child; (child = 2 * at + 1) < n; at = child) {
        if (child + 1 < n && kr_less_X(v + child, v + child + 1, skip, kind)) child++;
        if (!kr_less_X(v + at, v + child, skip, kind)) return;
        kr_swap_X(v + at, v + child);
    }
}
KR_UNUSED KR_NOINLINE static void kr_heap_sort_X(ITEM_X* v, size_t n, size_t skip, int kind) {
    for (size_t i = n / 2; i-- > 0;) kr_heap_down_X(v, n, i, skip, kind);
    while (n > 1) {
        kr_swap_X(v, v + --n);
        kr_heap_down_X(v, n, 0, skip, kind);
    }
}

/* Sorts up to KR_SMALL_X texts: each one moves to the left until it is in its place, and its key with it. */
KR_UNUSED static void kr_sort_small_X(ITEM_X* v, size_t n, size_t skip, int kind) {
    if (n < 2) return;
    uint64_t keys[KR_SMALL_X];
    for (;;) {
        uint64_t differ = 0;
        keys[0] = kr_key_X(v, skip, kind);
        for (size_t i = 1; i < n; i++) {
            keys[i] = kr_key_X(v + i, skip, kind);
            differ |= keys[i] ^ keys[0];
        }
        /* If the keys are the same for half of their length, better ones are worth the time. */
        if (KR_LIKELY(differ >> 32 != 0)) break;
        size_t far = v[0].len;
        for (size_t i = 1; i < n && differ == 0 && far > skip; i++) {
            if (v[i].len < far || kr_memcmp(v[0].ptr + skip, v[i].ptr + skip, far - skip) != 0) far = kr_common_call_X(v, v + i, skip);
        }
        size_t shared = differ == 0 ? far : kr_shared_X(keys[0], differ, skip);
        if (shared == skip) break;
        skip = shared;
    }
    for (size_t i = 1; i < n; i++) {
        uint64_t key = keys[i];
        if (!kr_less_with_X(v + i, key, v + i - 1, keys[i - 1], skip)) continue;
        ITEM_X item = v[i];
        size_t at = i;
        do {
            keys[at] = keys[at - 1];
            v[at] = v[at - 1];
            at--;
        } while (at > 0 && kr_less_with_X(&item, key, v + at - 1, keys[at - 1], skip));
        keys[at] = key;
        v[at] = item;
    }
}

/* Moves the texts that come before `pivot` to the front, and says how many. With `and_equal`, the ones that are equal to it go
 * there as well. `shared` becomes the number of bytes that all of them have in common with `pivot`. */
KR_INLINE size_t kr_split_X(ITEM_X* v, size_t n, const ITEM_X* pivot, bool and_equal, size_t skip, int kind, bool whole_texts, size_t* shared) {
    /* The first one waits outside, so there is a gap. Each text goes to the place behind those that are on the left
     * already, and the one from there goes into the gap. */
    ITEM_X first = v[0], *gap = v;
    size_t left = 0;
    uint64_t key = kr_key_X(pivot, skip, kind), differ = 0;
    kr_u128 whole = (kr_u128)key << 64 | pivot->len;
    bool is_long = pivot->len > skip + 8;
    size_t from = skip / 32 * 32;
    for (ITEM_X* at = v + 1;; at++) {
        bool end = at == v + n;
        if (end) at = &first;
        bool is_left;
        if (whole_texts) {
            is_left = and_equal ? !kr_less_from_X(pivot, at, from) : kr_less_from_X(at, pivot, from);
        } else {
            uint64_t its_key = kr_key_X(at, skip, kind);
            differ |= its_key ^ key;
            /* With the same key, the shorter one comes first if one of the two ends in it. So texts that are the same need no guess. */
            kr_u128 its = (kr_u128)its_key << 64 | at->len;
            is_left = and_equal ? its <= whole : its < whole;
            if (is_long && its_key == key && at->len > skip + 8) {
                is_left = and_equal ? !kr_less_from_X(pivot, at, skip + 8) : kr_less_from_X(at, pivot, skip + 8);
            }
        }
        *gap = v[left];
        v[left] = *at;
        gap = at;
        left += is_left;
        if (end) break;
    }
    if (!whole_texts) *shared = kr_shared_X(key, differ, skip);
    return left;
}

KR_UNUSED static const ITEM_X* kr_median_X(const ITEM_X* a, const ITEM_X* b, const ITEM_X* c, size_t skip, int kind) {
    bool b_a = kr_less_X(a, b, skip, kind), c_a = kr_less_X(a, c, skip, kind);
    if (b_a != c_a) return a;
    return kr_less_X(b, c, skip, kind) != b_a ? c : b;
}
KR_UNUSED static const ITEM_X* kr_median_of_many_X(const ITEM_X* a, const ITEM_X* b, const ITEM_X* c, size_t n, size_t skip, int kind) {
    if (n >= 8) {
        size_t part = n / 8;
        a = kr_median_of_many_X(a, a + part * 4, a + part * 7, part, skip, kind);
        b = kr_median_of_many_X(b, b + part * 4, b + part * 7, part, skip, kind);
        c = kr_median_of_many_X(c, c + part * 4, c + part * 7, part, skip, kind);
    }
    return kr_median_X(a, b, c, skip, kind);
}

/* With `is_after`, there is a text before `v`, and it isn't larger than any of these. With `is_before`, there is one behind them,
 * and it isn't smaller. */
KR_UNUSED static void kr_quick_X(ITEM_X* v, size_t n, int limit, bool is_after, bool is_before, size_t skip, int kind) {
    while (n > KR_SMALL_X) {
        /* What these two have in common, all texts between them have as well. The two themselves can have less in common with the
         * others than `skip`, so nobody may compare them from there on. */
        size_t between = is_after && is_before ? kr_common_all_X(v - 1, v + n) : 0;
        if (between > skip) skip = between;
        if (skip >= 8) kind = KR_LONG_X;
        if (limit-- == 0) {
            kr_heap_sort_X(v, n, skip, kind);
            return;
        }
        size_t part = n / 8;
        const ITEM_X *b = v + part * 4, *c = v + part * 7;
        const ITEM_X* found = n < 64 ? kr_median_X(v, b, c, skip, kind) : kr_median_of_many_X(v, b, c, part, skip, kind);
        kr_swap_X(v, v + (found - v));
        ITEM_X pivot = v[0];
        /* If the smallest possible text is the pivot, those that are equal to it are done after this. */
        bool and_equal = is_after && kr_common_all_X(v - 1, &pivot) == pivot.len && v[-1].len == pivot.len;
        /* Where many keys are the same but not the texts, the processor can't guess which. So these are compared as a whole. */
        size_t same = 0;
        if (pivot.len > skip + 8) {
            uint64_t key = kr_key_X(&pivot, skip, kind);
            for (size_t i = 0; i < 8; i++) {
                const ITEM_X* one = v + part / 2 + part * i;
                same += kr_key_X(one, skip, kind) == key && one->len > skip + 8;
            }
        }
        bool whole_texts = same >= 2;
        size_t left = and_equal ? kr_split_X(v + 1, n - 1, &pivot, true, skip, kind, whole_texts, &skip) : kr_split_X(v + 1, n - 1, &pivot, false, skip, kind, whole_texts, &skip);
        kr_swap_X(v, v + left);
        if (!and_equal) kr_quick_X(v, left, limit, is_after, true, skip, kind);
        is_after = true;
        v += left + 1;
        n -= left + 1;
    }
    kr_sort_small_X(v, n, skip, kind);
}

KR_UNUSED static void kr_sort_texts_X(ITEM_X* v, size_t n) {
    if (n < 2) return;
    /* Often a list is in order already, or the wrong way round. */
    bool falls = kr_less_from_X(v + n / 2, v, 0);
    size_t run = 1;
    while (run < n && !(falls ? kr_less_from_X(v + run - 1, v + run, 0) : kr_less_from_X(v + run, v + run - 1, 0))) run++;
    if (run < n) {
        int kind = n <= KR_SMALL_X ? KR_LOOSE_X : KR_LONG_X;
        for (size_t i = 0; i < n && kind != KR_LOOSE_X; i++) {
            if (v[i].len < 8) kind = v[i].len == 0 || ((uintptr_t)v[i].ptr & 7) != 0 ? KR_LOOSE_X : KR_ALIGNED_X;
        }
        kr_quick_X(v, n, 2 * (63 - __builtin_clzll((unsigned long long)n)), false, false, 0, kind);
    } else if (falls) {
        for (size_t i = 0; i < n / 2; i++) kr_swap_X(v + i, v + n - 1 - i);
    }
}
