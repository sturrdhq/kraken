/* `list.sort_by(before)`, written out once for each call: ITEM_X, CLOSURE_X and the ending _X are filled in, and BEFORE_X(a, b)
 * calls the closure with the items at `a` and `b`. Equal items keep their order.
 *
 * The plan is the one of driftsort, the stable sort of Rust: it takes the runs that are in order already, sorts the rest
 * with a quicksort that writes the smaller items to one side of `scratch` and the others to the other side, and merges.
 * Nearly nothing depends on a guess of the processor.
 *
 * The closure can be anything. If it contradicts itself, the order is some order, but each item is still there exactly
 * once. The same holds if it crashes: until a part is done, either the list or `scratch` has all of its items, and a
 * KrHole_X brings back what is missing in the list. */
typedef struct { ITEM_X* at; const ITEM_X* from; const ITEM_X* end; } KrHole_X;
KR_UNUSED static inline void kr_fill_X(KrHole_X* h) {
    if (h->from != h->end) memcpy(h->at, h->from, (size_t)(h->end - h->from) * sizeof(ITEM_X));
}
typedef struct { ITEM_X* items; size_t size; } KrScratch_X;
KR_UNUSED static inline void kr_scratch_free_X(KrScratch_X* scratch) { kr_free(scratch->items, scratch->size); }

/* The items from `v` on are in order. `last` comes after them and moves to its place. */
KR_UNUSED static inline void kr_insert_X(ITEM_X* v, ITEM_X* last, CLOSURE_X f) {
    if (!BEFORE_X(last, last - 1)) return;
    ITEM_X item = *last;
    __attribute__((cleanup(kr_fill_X))) KrHole_X hole = {last, &item, &item + 1};
    do {
        *hole.at = hole.at[-1];
        hole.at--;
    } while (hole.at != v && BEFORE_X(&item, hole.at - 1));
}

/* Merges the two halves of `v` into `to`, from both ends at once. False if the closure contradicts itself: then items are
 * missing in `to`, and others are there twice. */
KR_UNUSED static inline bool kr_merge_halves_X(const ITEM_X* v, size_t n, ITEM_X* to, CLOSURE_X f) {
    size_t half = n / 2;
    const ITEM_X *left = v, *right = v + half, *left_last = v + half - 1, *right_last = v + n - 1;
    ITEM_X* to_last = to + n - 1;
    for (size_t i = 0; i < half; i++) {
        bool is_left = !BEFORE_X(right, left);
        *to++ = *(is_left ? left : right);
        left += is_left;
        right += !is_left;
        bool is_right = !BEFORE_X(right_last, left_last);
        *to_last-- = *(is_right ? right_last : left_last);
        right_last -= is_right;
        left_last -= !is_right;
    }
    if (n % 2 != 0) {
        bool is_left = left <= left_last;
        *to = *(is_left ? left : right);
        left += is_left;
        right += !is_left;
    }
    return left == left_last + 1 && right == right_last + 1;
}

KR_UNUSED static inline void kr_sort4_X(const ITEM_X* v, ITEM_X* to, CLOSURE_X f) {
    bool first = BEFORE_X(v + 1, v), second = BEFORE_X(v + 3, v + 2);
    const ITEM_X *a = v + first, *b = v + !first, *c = v + 2 + second, *d = v + 2 + !second;
    bool c_a = BEFORE_X(c, a), d_b = BEFORE_X(d, b);
    const ITEM_X *low = c_a ? c : a, *high = d_b ? b : d;
    const ITEM_X *left = c_a ? a : (d_b ? c : b), *right = d_b ? d : (c_a ? b : c);
    bool swap = BEFORE_X(right, left);
    to[0] = *low;
    to[1] = *(swap ? right : left);
    to[2] = *(swap ? left : right);
    to[3] = *high;
}

KR_UNUSED static inline void kr_sort8_X(const ITEM_X* v, ITEM_X* to, ITEM_X* scratch, CLOSURE_X f) {
    kr_sort4_X(v, scratch, f);
    kr_sort4_X(v + 4, scratch + 4, f);
    if (!kr_merge_halves_X(scratch, 8, to, f)) memcpy(to, v, 8 * sizeof(ITEM_X));
}

/* Large items are only moved where they have to. */
#define KR_IS_LARGE_X (sizeof(ITEM_X) > 85)
#define KR_SMALL_X (KR_IS_LARGE_X ? 16 : 32)

/* Sorts up to KR_SMALL_X items. `scratch` has room for 16 more. */
KR_UNUSED static void kr_sort_small_X(ITEM_X* v, size_t n, ITEM_X* scratch, CLOSURE_X f) {
    if (n < 2) return;
    if (KR_IS_LARGE_X) {
        for (size_t i = 1; i < n; i++) kr_insert_X(v, v + i, f);
        return;
    }
    size_t half = n / 2, done = 1;
    if (n >= 16) {
        kr_sort8_X(v, scratch, scratch + n, f);
        kr_sort8_X(v + half, scratch + half, scratch + n + 8, f);
        done = 8;
    } else if (n >= 8) {
        kr_sort4_X(v, scratch, f);
        kr_sort4_X(v + half, scratch + half, f);
        done = 4;
    } else {
        scratch[0] = v[0];
        scratch[half] = v[half];
    }
    for (size_t start = 0; start <= half; start += half) {
        size_t end = start == 0 ? half : n;
        for (size_t i = start + done; i < end; i++) {
            scratch[i] = v[i];
            kr_insert_X(scratch + start, scratch + i, f);
        }
    }
    __attribute__((cleanup(kr_fill_X))) KrHole_X all = {v, scratch, scratch + n};
    if (kr_merge_halves_X(scratch, n, v, f)) all.from = all.end;
}

KR_UNUSED static inline const ITEM_X* kr_median_X(const ITEM_X* a, const ITEM_X* b, const ITEM_X* c, CLOSURE_X f) {
    bool b_a = BEFORE_X(a, b), c_a = BEFORE_X(a, c);
    if (b_a != c_a) return a;
    return BEFORE_X(b, c) != b_a ? c : b;
}
KR_UNUSED static const ITEM_X* kr_median_of_many_X(const ITEM_X* a, const ITEM_X* b, const ITEM_X* c, size_t n, CLOSURE_X f) {
    if (n >= 8) {
        size_t part = n / 8;
        a = kr_median_of_many_X(a, a + part * 4, a + part * 7, part, f);
        b = kr_median_of_many_X(b, b + part * 4, b + part * 7, part, f);
        c = kr_median_of_many_X(c, c + part * 4, c + part * 7, part, f);
    }
    return kr_median_X(a, b, c, f);
}

/* Moves the items that come before the one at `middle` to the front, and says how many. With `and_equal`, the ones that
 * are equal to it go there as well, and it too.
 *
 * What the closure works out for the item at `middle` is the same each time. clang only takes it out of the loop if it
 * knows `and_equal` from the start, and that nothing the closure reads is in `scratch`. */
KR_UNUSED static inline __attribute__((always_inline)) size_t kr_split_X(ITEM_X* v, size_t n, ITEM_X* restrict scratch, size_t middle, bool and_equal, CLOSURE_X f) {
    const ITEM_X* of = v + middle;
    ITEM_X* from_end = scratch + n;
    size_t left = 0;
    for (size_t i = 0, end = middle;; end = n) {
        /* clang does not unroll this by itself, and it makes the sorting of numbers a tenth faster. */
        #pragma clang loop unroll_count(4)
        for (; i < end; i++) {
            bool is_left = and_equal ? !BEFORE_X(of, v + i) : BEFORE_X(v + i, of);
            from_end--;
            ITEM_X* to = is_left ? scratch : from_end;
            to[left] = v[i];
            left += is_left;
        }
        if (end == n) break;
        from_end--;
        *(and_equal ? scratch + left : from_end + left) = v[i++];
        left += and_equal;
    }
    memcpy(v, scratch, left * sizeof(ITEM_X));
    for (size_t i = left; i < n; i++) v[i] = scratch[n - 1 - (i - left)];
    return left;
}

KR_UNUSED static void kr_sort_runs_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t room, bool eager, CLOSURE_X f);

/* `scratch` has room for all items. If the splits are bad `limit` times, the items are merged instead. All items are equal to
 * `before` or come after it. */
KR_UNUSED static void kr_quicksort_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t room, int limit, const ITEM_X* before, CLOSURE_X f) {
    while (n > KR_SMALL_X) {
        if (limit-- == 0) {
            kr_sort_runs_X(v, n, scratch, room, true, f);
            return;
        }
        size_t part = n / 8;
        const ITEM_X *b = v + part * 4, *c = v + part * 7;
        const ITEM_X* found = n < 64 ? kr_median_X(v, b, c, f) : kr_median_of_many_X(v, b, c, part, f);
        size_t middle = (size_t)(found - v);
        ITEM_X pivot = *found;
        size_t left = 0;
        if (before == NULL || BEFORE_X(before, &pivot)) left = kr_split_X(v, n, scratch, middle, false, f);
        if (left == 0) {
            /* Nothing comes before it, so this takes away all that are equal to it. */
            left = kr_split_X(v, n, scratch, middle, true, f);
            v += left;
            n -= left;
            before = NULL;
            continue;
        }
        kr_quicksort_X(v + left, n - left, scratch, room, limit, &pivot, f);
        n = left;
    }
    kr_sort_small_X(v, n, scratch, f);
}
KR_UNUSED static inline int kr_log2_X(size_t n) { return 63 - __builtin_clzll((unsigned long long)n | 1); }

/* Merges the items before `middle` with the ones from there on. The shorter part goes to `scratch` first. */
KR_UNUSED static void kr_merge_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t middle, CLOSURE_X f) {
    if (middle == 0 || middle >= n) return;
    bool from_left = middle <= n - middle;
    size_t shorter = from_left ? middle : n - middle;
    memcpy(scratch, from_left ? v : v + middle, shorter * sizeof(ITEM_X));
    __attribute__((cleanup(kr_fill_X))) KrHole_X hole = {from_left ? v : v + middle, scratch, scratch + shorter};
    if (from_left) {
        const ITEM_X *right = v + middle, *end = v + n;
        while (hole.from != hole.end && right != end) {
            bool is_left = !BEFORE_X(right, hole.from);
            *hole.at = *(is_left ? hole.from : right);
            hole.at++;
            hole.from += is_left;
            right += !is_left;
        }
    } else {
        ITEM_X* to = v + n;
        do {
            const ITEM_X *left = hole.at - 1, *right = hole.end - 1;
            bool is_left = BEFORE_X(right, left);
            *--to = *(is_left ? left : right);
            hole.at -= is_left;
            hole.end -= !is_left;
        } while (hole.at != v && hole.end != hole.from);
    }
}

typedef struct { size_t n; bool sorted; } KrRun_X;

KR_UNUSED static void kr_sort_all_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t room, CLOSURE_X f) {
    kr_quicksort_X(v, n, scratch, room, 2 * kr_log2_X(n), NULL, f);
}

/* Swaps the first item of `a` with the last one of `b`, and so on. In a function of its own, because clang only makes good
 * code out of it, and out of the loops that look for a run, if they are apart. */
KR_UNUSED KR_NOINLINE static void kr_reverse_X(ITEM_X* restrict a, ITEM_X* restrict b, size_t n) {
    for (size_t i = 0; i < n; i++) {
        ITEM_X item = a[i];
        a[i] = b[n - 1 - i];
        b[n - 1 - i] = item;
    }
}

/* The next run from `v` on: one that is in order already, or some items that still have to be sorted. */
KR_UNUSED static KrRun_X kr_next_run_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t room, size_t good, bool eager, CLOSURE_X f) {
    if (n >= good && n >= 2) {
        size_t run = 2;
        bool falls = BEFORE_X(v + 1, v);
        /* Two loops, so that a list that is in order already needs only half the time. */
        if (falls) {
            while (run < n && BEFORE_X(v + run, v + run - 1)) run++;
        } else {
            while (run < n && !BEFORE_X(v + run, v + run - 1)) run++;
        }
        if (run >= good) {
            if (falls) kr_reverse_X(v, v + run - run / 2, run / 2);
            return (KrRun_X){run, true};
        }
    }
    if (!eager) return (KrRun_X){good < n ? good : n, false};
    size_t run = n < KR_SMALL_X ? n : KR_SMALL_X;
    kr_quicksort_X(v, run, scratch, room, 0, NULL, f);
    return (KrRun_X){run, true};
}

/* Two runs next to each other become one. If both still have to be sorted, that can wait, as long as `scratch` has room. */
KR_UNUSED static KrRun_X kr_join_X(ITEM_X* v, KrRun_X a, KrRun_X b, ITEM_X* scratch, size_t room, CLOSURE_X f) {
    size_t n = a.n + b.n;
    if (n <= room && !a.sorted && !b.sorted) return (KrRun_X){n, false};
    if (!a.sorted) kr_sort_all_X(v, a.n, scratch, room, f);
    if (!b.sorted) kr_sort_all_X(v + a.n, b.n, scratch, room, f);
    kr_merge_X(v, n, scratch, a.n, f);
    return (KrRun_X){n, true};
}

/* Finds the runs and merges them in the order of a powersort, so that both sides of a merge are about as long. */
KR_UNUSED static void kr_sort_runs_X(ITEM_X* v, size_t n, ITEM_X* scratch, size_t room, bool eager, CLOSURE_X f) {
    unsigned long long scale = ((1ull << 62) + n - 1) / n;
    size_t good = n - n / 2 < 64 ? n - n / 2 : 64;
    if (n > 4096) {
        int shift = (1 + kr_log2_X(n)) / 2;
        good = (((size_t)1 << shift) + (n >> shift)) / 2;
    }
    KrRun_X runs[66];
    int depths[66], count = 0;
    KrRun_X last = {0, true};
    for (size_t at = 0;;) {
        KrRun_X next = {0, true};
        int depth = 0;
        if (at < n) {
            next = kr_next_run_X(v + at, n - at, scratch, room, good, eager, f);
            unsigned long long x = scale * (2 * at - last.n), y = scale * (2 * at + next.n);
            depth = x == y ? 64 : __builtin_clzll(x ^ y);
        }
        while (count > 1 && depths[count - 1] >= depth) {
            KrRun_X left = runs[--count];
            last = kr_join_X(v + at - left.n - last.n, left, last, scratch, room, f);
        }
        runs[count] = last;
        depths[count++] = depth;
        if (at >= n) break;
        at += next.n;
        last = next;
    }
    if (!last.sorted) kr_sort_all_X(v, n, scratch, room, f);
}

KR_UNUSED static void kr_sort_by_X(ITEM_X* v, size_t n, CLOSURE_X f) {
    if (n <= 20) {
        for (size_t i = 1; i < n; i++) kr_insert_X(v, v + i, f);
        return;
    }
    size_t size = sizeof(ITEM_X) != 0 ? sizeof(ITEM_X) : 1;
    /* Room for all items makes it faster, but for a long list, half of it has to do. */
    size_t room = n < 8000000 / size ? n : 8000000 / size;
    if (room < n - n / 2) room = n - n / 2;
    if (room < 48) room = 48;
    if (room * size <= 4096) {
        ITEM_X scratch[4096 / (sizeof(ITEM_X) != 0 ? sizeof(ITEM_X) : 1) + 1];
        kr_sort_runs_X(v, n, scratch, 4096 / size, n <= 2 * KR_SMALL_X, f);
        return;
    }
    __attribute__((cleanup(kr_scratch_free_X))) KrScratch_X scratch = {kr_xmalloc(room * size), room * size};
    kr_sort_runs_X(v, n, scratch.items, room, n <= 2 * KR_SMALL_X, f);
}
